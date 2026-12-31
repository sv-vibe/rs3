//! Draws the settings of `table` for the chosen scope, and the parts other pages are built from.
use super::{
    Settings, Text, inherit, look::{self, Switch, select}, pages, picker,
    table::{Control, Page, SETTINGS, Setting, Where, mixed_instructions},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, Textarea},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::settings::{contract, project::{self, Source}, same, scoped::{self, Change}};
use serde_json::{Value, json};

/// One row: a name, what it means, and the control on its right.
#[derive(IntoElement)]
pub struct Line {
    id: ElementId,
    title: SharedString,
    text: SharedString,
    beside: Vec<AnyElement>,
    control: Option<AnyElement>,
    below: Vec<AnyElement>,
    is_sought: bool,
}

impl Line {
    pub fn new(id: impl Into<SharedString>, title: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self { id: ElementId::Name(id.into()), title: title.into(), text: text.into(), beside: vec![], control: None, below: vec![], is_sought: false }
    }

    /// Put next to the title.
    pub fn beside(mut self, element: impl IntoElement) -> Self {
        self.beside.push(element.into_any_element());
        self
    }

    pub fn control(mut self, element: impl IntoElement) -> Self {
        self.control = Some(element.into_any_element());
        self
    }

    pub fn below(mut self, element: impl IntoElement) -> Self {
        self.below.push(element.into_any_element());
        self
    }
}

/// How wide the rows of a page are.
pub fn page_width(window: &Window) -> f32 {
    let window = f32::from(crate::titlebar::room(window).width);
    let gap = if window < 640. { 0. } else if window < 1024. { 24. } else { 40. };
    let list = if window < super::NARROW { super::RAIL_WIDTH } else { super::NAV_WIDTH };
    (window - 2. * gap).min(1280.) - list - 48.
}

impl RenderOnce for Line {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors;
        let narrow = page_width(window) < 512.;
        let words = v_flex()
            .min_w_0()
            .gap_1()
            .map(|words| if narrow { words.w_full() } else { words.flex_1() })
            .child(h_flex().min_h(px(20.)).gap_1p5().child(div().min_w_0().text_sm().line_height(px(20.)).font_weight(FontWeight::MEDIUM).child(self.title.clone())).children(self.beside))
            .when(!self.text.is_empty(), |words| words.child(div().max_w(px(672.)).text_xs().line_height(relative(1.5)).text_color(colors.muted_foreground).child(self.text)));
        v_flex()
            .id(self.id)
            .role(Role::Group)
            .aria_label(self.title)
            .group("row")
            .px_4()
            .py_3()
            .gap_2()
            .when(self.is_sought, |line| line.bg(colors.primary.opacity(0.08)))
            .child(
                div().flex().map(|line| if narrow { line.flex_col().gap_3() } else { line.items_center().gap_8() }).child(words).children(self.control.map(|control| h_flex().flex_none().max_w_full().gap_2().child(control))),
            )
            .children(self.below)
    }
}

/// A titled card of rows.
pub fn section(title: impl Into<SharedString>, action: Option<AnyElement>, rows: Vec<AnyElement>, cx: &App) -> AnyElement {
    let card = look::card(cx).children(rows.into_iter().enumerate().map(|(index, row)| look::divided(index, row, cx)).collect::<Vec<_>>());
    plain_section(title, action, card.into_any_element())
}

/// A title with something else than a card of rows below it.
pub fn plain_section(title: impl Into<SharedString>, action: Option<AnyElement>, body: AnyElement) -> AnyElement {
    let title: SharedString = title.into();
    let has_heading = !title.is_empty() || action.is_some();
    v_flex()
        .id(ElementId::Name(format!("section-{title}").into()))
        .role(Role::Region)
        .aria_label(title.clone())
        .w_full()
        .gap(px(10.))
        .when(has_heading, |section| section.child(h_flex().min_h(px(28.)).px_4().gap_4().justify_between().child(look::heading(title)).children(action)))
        .child(body)
        .into_any_element()
}

/// Says that there is nothing, or why.
pub fn note(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let text: SharedString = text.into();
    div().id(ElementId::Name(format!("note-{text}").into())).role(Role::Status).aria_label(text.clone()).px_4().py_3().text_sm().text_color(cx.theme().colors.muted_foreground).child(text).into_any_element()
}

pub fn problem(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let text: SharedString = text.into();
    div().id(ElementId::Name(format!("problem-{text}").into())).role(Role::Alert).aria_label(text.clone()).px_4().py_2().text_sm().text_color(cx.theme().colors.danger).child(text).into_any_element()
}

/// A line that opens more, such as "Advanced".
pub fn fold(id: &str, title: impl Into<SharedString>, is_open: bool, cx: &mut Context<Settings>) -> AnyElement {
    let (key, title): (String, SharedString) = (id.to_owned(), title.into());
    let muted = cx.theme().colors.muted_foreground;
    Button::new(ElementId::Name(format!("fold-{id}").into()))
        .ghost()
        .xsmall()
        .w_full()
        .h(px(40.))
        .rounded(px(0.))
        .px_4()
        .accessibility_label(title.clone())
        .child(h_flex().w_full().gap_1p5().font_weight(FontWeight::MEDIUM).text_color(muted).child(Icon::new(if is_open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(14.))).child(title))
        .aria_expanded(is_open)
        .on_click(cx.listener(move |this, _, _, cx| this.fold(&key, cx)))
        .into_any_element()
}

/// How wide the field of a list of choices is, by its longest name.
fn field_width<'a>(names: impl Iterator<Item = &'a str>) -> f32 {
    match names.map(|name| name.chars().count()).max().unwrap_or(0) {
        0..=16 => 160.,
        17..=20 => 176.,
        21..=27 => 224.,
        _ => 288.,
    }
}

/// A button that opens a menu of named choices: each with whether it is the current one, and why
/// it cannot be chosen.
pub fn choice(id: impl Into<SharedString>, name: impl Into<SharedString>, label: impl Into<SharedString>, options: Vec<(SharedString, bool, Option<SharedString>)>, disabled: bool, pick: impl Fn(usize, &mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let (label, name): (SharedString, SharedString) = (label.into(), name.into());
    let pick = std::rc::Rc::new(pick);
    let width = field_width(options.iter().map(|(name, ..)| name.as_ref()).chain([label.as_ref()]));
    select(ElementId::Name(id.into()), label.clone(), width, cx)
        .accessibility_label(format!("{name}: {label}"))
        .disabled(disabled)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            options.iter().enumerate().fold(menu.min_w(px(width)), |menu, (index, (label, is_current, refused))| {
                let pick = pick.clone();
                let label: SharedString = refused.as_ref().map_or(label.clone(), |why| format!("{label} ({why})").into());
                menu.item(PopupMenuItem::new(label).checked(*is_current).disabled(refused.is_some()).on_click(move |_, window, cx| pick(index, window, cx)))
            })
        })
        .into_any_element()
}

/// All parts of the page, from top to bottom.
pub fn render(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let mut parts: Vec<AnyElement> = pages::before(this, window, cx);
    let mut blocks: Vec<Vec<String>> = parts.iter().map(|_| vec![]).collect();
    let shown: Vec<&'static Setting> = SETTINGS.iter().filter(|setting| setting.page == this.page && is_shown(this, setting, cx)).collect();
    if shown.iter().any(|setting| setting.place != Where::Device)
        && let Some(why) = this.out_of_reach("settings:write", cx)
    {
        parts.push(div().child(note(why.replace("this setting", "these settings"), cx)).into_any_element());
        blocks.push(vec![]);
    }
    for group in shown.chunk_by(|a, b| a.section == b.section) {
        let title = group[0].section;
        if let Control::Whole(draw) = group[0].control {
            parts.push(draw(this, window, cx));
            blocks.push(group.iter().map(|setting| setting.id()).collect());
            continue;
        }
        let mut rows: Vec<AnyElement> = group.iter().filter(|setting| !setting.is_advanced).map(|setting| setting_row(this, setting, window, cx)).collect();
        if group.iter().any(|setting| setting.is_advanced) {
            let id = format!("advanced {title}");
            let is_open = this.open.contains(&id);
            rows.push(fold(&id, "Advanced", is_open, cx));
            if is_open {
                rows.extend(group.iter().filter(|setting| setting.is_advanced).map(|setting| setting_row(this, setting, window, cx)));
            }
        }
        rows.extend(pages::inside(this, title, window, cx));
        parts.push(section(title, None, rows, cx));
        blocks.push(group.iter().map(|setting| setting.id()).collect());
        let more = pages::below(this, title, window, cx);
        blocks.extend(more.iter().map(|_| vec![]));
        parts.extend(more);
    }
    parts.extend(pages::after(this, window, cx));
    this.blocks = blocks;
    parts
}

pub(super) fn is_shown(this: &Settings, setting: &Setting, cx: &App) -> bool {
    let is_project = this.now.scope.is_project();
    if !setting.is_read() || is_project && setting.key == "snoozePresets" {
        return false;
    }
    if setting.key == "boringSidebarMultilineRows" {
        return false;
    }
    if setting.key == "deleteOldToolCalls" && (is_project || !this.now.scope.environments.iter().filter_map(|id| this.hub.read(cx).remote(id)).any(|remote| remote.is_connected())) {
        return false;
    }
    if setting.key == "worktreeCleanup" {
        let has_rules = this.now.targets.first().is_some_and(|target| target.sources.get(setting.key) == Some(&Source::Project) && target.settings[setting.key]["mode"] == "custom");
        return if setting.fields == ["mode"] { is_project } else { !is_project || has_rules };
    }
    let settings = this.now.targets.first().map(|target| &target.settings);
    let hub = this.hub.read(cx);
    let can = setting.needs.is_none_or(|need| this.now.scope.environments.iter().filter_map(|id| hub.remote(id)).filter(|remote| remote.is_connected()).all(|remote| remote.can(need)));
    can && setting.shown.is_none_or(|shown| settings.is_some_and(shown))
}

impl Setting {
    /// The setting's value in one target.
    pub fn read(&self, settings: &Value, project: Option<&str>) -> Value {
        if self.key == "worktreeCleanup" {
            if self.fields == ["mode"] {
                return settings["worktreeCleanup"]["mode"].clone();
            }
            return project::worktree_cleanup(settings, project).get(self.fields[0]).cloned().unwrap_or_default();
        }
        scoped::pick(&settings[self.key], self.fields)
    }

    /// The change that gives it this value.
    pub fn write(&self, value: Value, is_project: bool) -> Change {
        Change::Set(match self.fields {
            [field] if self.key == "worktreeCleanup" && *field != "mode" && is_project => json!({ "worktreeCleanup": { "mode": "custom", "rules": { *field: value } } }),
            [field] if self.key == "worktreeCleanup" && *field != "mode" => json!({ "storageCleanup": { *field: value } }),
            [field] => json!({ self.key: { *field: value } }),
            _ => json!({ self.key: value }),
        })
    }

    pub fn default(&self) -> Value {
        match self.fields {
            // The web app has no such setting.
            _ if self.key == "reducedMotion" => "system".into(),
            [field] if self.key == "worktreeCleanup" => contract().default("storageCleanup")[*field].clone(),
            fields => scoped::pick(contract().default(self.key), fields),
        }
    }
}

/// What a row shows: one value, or that the targets differ.
pub struct Shown {
    pub value: Value,
    pub is_mixed: bool,
    pub source: Option<Source>,
    /// Why it cannot be changed.
    pub lock: Option<SharedString>,
}

impl Settings {
    pub(super) fn shown(&self, setting: &Setting, cx: &App) -> Shown {
        if setting.place == Where::Device {
            return Shown { value: self.hub.read(cx).client(setting.key), is_mixed: false, source: Some(Source::Environment), lock: (self.reach() != super::Reach::Device && self.now.scope.is_project()).then(|| "Saved on this device. Select All projects to change it.".into()) };
        }
        let values: Vec<Value> = self.now.targets.iter().map(|target| setting.read(&target.settings, target.project.as_deref())).collect();
        let is_mixed = values.windows(2).any(|pair| !same(&pair[0], &pair[1]));
        let source = scoped::source(&self.now.targets, &[setting.key]);
        let backed = contract().project_file.get(setting.key).map(|backed| &backed.built_in);
        let value = values.into_iter().next().unwrap_or_default();
        let value = if value.is_null() { backed.cloned().unwrap_or(value) } else { value };
        Shown { value, is_mixed, source, lock: self.lock(setting, cx).map(Into::into) }
    }

    pub(super) fn shown_text(&self, setting: &Setting, cx: &App) -> String {
        let shown = self.shown(setting, cx);
        match shown.value {
            _ if shown.is_mixed => String::new(),
            Value::Number(number) => format!("{:.0}", number.as_f64().unwrap_or_default()),
            value => value.as_str().unwrap_or_default().to_owned(),
        }
    }

    /// Why a setting cannot be changed here, in the web app's order.
    fn lock(&self, setting: &Setting, cx: &App) -> Option<String> {
        let hub = self.hub.read(cx);
        let remotes: Vec<_> = self.now.scope.environments.iter().filter_map(|id| hub.remote(id)).collect();
        let key = if setting.key == "worktreeCleanup" { "storageCleanup" } else { setting.key };
        let path = if setting.fields.len() == 1 && setting.fields != ["mode"] { format!("{key}.{}", setting.fields[0]) } else { key.to_owned() };
        if let Some(managed) = remotes.iter().find(|remote| scoped::is_locked(remote.policy(), &path) || scoped::is_locked(remote.policy(), setting.key)) {
            return Some(format!("Managed by {}.", managed.policy()["organization"].as_str().unwrap_or("your organization")));
        }
        let access = if setting.key == "autoUpdateProviders" { "providers:manage" } else { "settings:write" };
        self.out_of_reach(access, cx).or_else(|| (self.now.scope.is_project() && setting.place == Where::Environment).then(|| "Environment-wide setting. Select All projects to change it.".into()))
    }

    /// Why none of the chosen environments can be changed.
    fn out_of_reach(&self, access: &str, cx: &App) -> Option<String> {
        let hub = self.hub.read(cx);
        let remotes: Vec<_> = self.now.scope.environments.iter().filter_map(|id| hub.remote(id)).collect();
        let ready: Vec<_> = remotes.iter().filter(|remote| remote.is_connected() && remote.config.is_some()).collect();
        if ready.is_empty() {
            return Some(if remotes.iter().any(|remote| remote.is_connected()) { "Loading…" } else { "Reconnect the selected environment to change this setting." }.into());
        }
        let refusing: Vec<&str> = ready.iter().filter(|remote| remote.session.is_some() && !remote.may(access)).map(|remote| remote.label.as_ref()).collect();
        (!refusing.is_empty()).then(|| format!("This connection lacks permission to change settings on {}.", refusing.join(", ")))
    }

    pub(super) fn set(&mut self, setting: &Setting, value: Value, cx: &mut Context<Self>) {
        // The web app's contract does not know this one, and a plan drops what the contract does not know.
        if setting.key == "reducedMotion" {
            return self.hub.update(cx, |hub, cx| hub.save_client([(setting.key.to_owned(), value)].into_iter().collect(), cx));
        }
        self.save(setting.write(value, self.now.scope.is_project()), cx);
    }

    /// A project goes back to what it inherits, an environment to the built-in value.
    fn reset(&mut self, setting: &'static Setting, cx: &mut Context<Self>) {
        self.fields.remove(&setting.id());
        if self.now.scope.is_project() {
            let fields = if setting.fields == ["mode"] && setting.key == "worktreeCleanup" { vec![] } else { setting.fields.to_vec() };
            return self.save(Change::Clear { keys: vec![setting.key], fields }, cx);
        }
        self.set(setting, setting.default(), cx);
        if setting.page == Page::Appearance {
            pages::appearance::show(self, cx);
        }
    }
}

fn setting_row(this: &mut Settings, setting: &'static Setting, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let shown = this.shown(setting, cx);
    let is_project = this.now.scope.is_project();
    let text = if is_project && !setting.project_text.is_empty() { setting.project_text } else { setting.text };
    let text = if setting.key == "followUpBehavior" {
        use rs3_core::store::SendShortcut;
        match crate::preferences::get(cx).send_shortcut {
            SendShortcut::Enter => text,
            SendShortcut::ModEnter => "Queue follow-ups while the agent runs or steer the current run. Press Ctrl + Shift + Enter to do the opposite for one message.",
            SendShortcut::ModEnterMultiline => "Queue follow-ups while the agent runs or steer the current run. To do the opposite, press Ctrl + Enter for one line or Ctrl + Shift + Enter for multiple lines.",
        }
    } else if setting.key == "backgroundActivity" && !shown.is_mixed && let Some(target) = this.now.targets.first() {
        pages::storage::background_text(&target.settings)
    } else { text };
    let id = setting.id();
    let can_reset = shown.lock.is_none() && if is_project { shown.source != Some(Source::Environment) && shown.source != Some(Source::File) && overrides(this, setting) } else { shown.is_mixed || !same(&shown.value, &setting.default()) && !is_built_in(this, setting, cx) };
    let mut line = Line::new(format!("setting-{id}"), setting.title, text);
    line.is_sought = this.sought.as_ref() == Some(&id);
    if setting.place != Where::Device && !this.now.targets.is_empty() {
        line = line.beside(inherit::button(this, setting, &shown, cx));
    }
    if let Some(why) = shown.lock.clone() {
        let name = why.clone();
        line = line.beside(div().id("lock").role(Role::Image).aria_label(why.clone()).child(Icon::new(IconName::Lock).size_3p5().text_color(cx.theme().colors.muted_foreground)).tooltip(move |window, cx| component::tooltip::Tooltip::new(name.clone()).build(window, cx)));
        // What holds for the whole page is said once at its top.
        if this.out_of_reach("settings:write", cx).as_deref() != Some(why.as_ref()) {
            line = line.below(div().text_xs().text_color(cx.theme().colors.muted_foreground).child(why));
        }
    }
    if setting.key == "sidebarRowLayout" && this.open.contains(setting.key) {
        line = line.below(pages::card::editor(this, cx));
    }
    if setting.key == "boringSidebarEnabled" && shown.value == true && let Some(nested) = SETTINGS.iter().find(|setting| setting.key == "boringSidebarMultilineRows") {
        line = line.below(div().border_l_2().border_color(cx.theme().border.opacity(0.6)).child(setting_row(this, nested, window, cx)));
    }
    if can_reset {
        let what = if is_project { "Reset to inherited value" } else { "Reset to default" };
        line = line.beside(Button::new("reset").ghost().xsmall().text_color(cx.theme().colors.muted_foreground).icon(IconName::Undo2).tooltip(what).accessibility_label(format!("{what}: {}", setting.title)).on_click(cx.listener(move |this, _, _, cx| this.reset(setting, cx))));
    }
    match setting.control {
        Control::Custom(_) if matches!(setting.key, "snoozePresets" | "trustedSites") => line.below(control(this, setting, &shown, window, cx)),
        Control::LongText { placeholder } => line.below(text_control(this, setting, &shown, placeholder, true, window, cx)),
        _ => line.control(control(this, setting, &shown, window, cx)),
    }
    .into_any_element()
}

/// A project's override of an object setting counts for a row only if it changes the row's fields.
fn overrides(this: &Settings, setting: &Setting) -> bool {
    this.now.targets.iter().any(|target| {
        let Some(environment) = this.now.environments.iter().find(|environment| environment.id == target.environment).and_then(|environment| environment.settings.as_ref()) else { return false };
        target.sources.get(setting.key) == Some(&Source::Project) && (setting.fields.is_empty() || setting.key == "worktreeCleanup" || !same(&setting.read(&target.settings, None), &setting.read(environment, None)))
    })
}

/// A value rs3.json may replace is null in the environment until someone sets it.
fn is_built_in(this: &Settings, setting: &Setting, _: &App) -> bool {
    contract().project_file.contains_key(setting.key) && this.now.targets.iter().all(|target| target.settings[setting.key].is_null())
}

fn control(this: &mut Settings, setting: &'static Setting, shown: &Shown, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let waits = setting.key == "notificationsOnlyWhenNeeded" && this.hub.read(cx).client("notificationMode") == "off";
    let disabled = shown.lock.is_some() || waits;
    let view = cx.entity();
    let id = format!("control-{}", setting.id());
    let mixed = shown.is_mixed;
    match setting.control {
        Control::Custom(draw) => draw(this, setting, window, cx),
        Control::Whole(_) => div().into_any_element(),
        Control::Switch => {
            let is_on = !mixed && shown.value == true;
            let switch = Switch::new(ElementId::Name(id.into())).checked(is_on).disabled(disabled).accessibility_label(if mixed { format!("{}, mixed", setting.title) } else { setting.title.into() }).on_click(cx.listener(move |this, on: &bool, _, cx| this.set(setting, json!(on), cx)));
            h_flex().gap_2().when(mixed, |line| line.child(div().text_xs().text_color(cx.theme().colors.muted_foreground).child("Mixed"))).child(switch).into_any_element()
        }
        Control::Toggle { on, off } => Switch::new(ElementId::Name(id.into())).checked(shown.value != off).disabled(disabled).accessibility_label(setting.title).on_click(cx.listener(move |this, is_on: &bool, _, cx| this.set(setting, json!(if *is_on { on } else { off }), cx))).into_any_element(),
        Control::Either(off, on) => {
            let is_on = shown.value == true;
            choice(id, setting.title, if is_on { on } else { off }, vec![(off.into(), !is_on, None), (on.into(), is_on, None)], disabled, move |index, _, cx| view.update(cx, |this, cx| this.set(setting, json!(index == 1), cx)), cx)
        }
        Control::Choice(options) => {
            let value = shown.value.as_str();
            let is_current = |option: &Option<&str>| !mixed && *option == value;
            let label = if this.now.targets.is_empty() && setting.place != Where::Device { "Unavailable" } else if mixed { "Mixed" } else { options.iter().find(|(option, _)| is_current(option)).map_or(value.unwrap_or("Not set"), |(_, label)| label) }.to_owned();
            let entries = options.iter().map(|(option, label)| ((*label).into(), is_current(option), if setting.key == "defaultRuntimeMode" { managed_mode(this, option.unwrap_or_default(), cx) } else { None })).collect();
            choice(id, setting.title, label, entries, disabled, move |index, _, cx| {
                let value = options[index].0.map_or(Value::Null, Value::from);
                view.update(cx, |this, cx| this.set(setting, value, cx));
            }, cx)
        }
        Control::Text { placeholder } => text_control(this, setting, shown, placeholder, false, window, cx),
        Control::LongText { .. } => div().into_any_element(),
        Control::Days { min, max, default } => days(this, setting, shown, (min, max, default), window, cx),
        Control::Model { none, writes_text } => {
            let label = model_label(this, &shown.value, mixed, none, cx);
            let current = shown.value["model"].as_str().map(|model| format!("{}\n{model}", shown.value["instanceId"].as_str().unwrap_or_default())).filter(|_| !mixed);
            let effort = (!mixed && !shown.value.is_null()).then(|| pages::providers::traits(this, &shown.value, disabled, setting, cx)).flatten();
            let model = select(ElementId::Name(id.into()), label.clone(), field_width([label.as_str()].into_iter()), cx).disabled(disabled).accessibility_label(format!("{}: {label}", setting.title)).on_click(cx.listener(move |this, _, window, cx| {
                let entries = pages::providers::model_entries(this, none, writes_text, cx);
                let view = cx.entity();
                picker::open(setting.title, entries, current.clone(), move |value, window, cx| {
                    if writes_text && let Some(id) = value.strip_prefix("generator:").filter(|_| !value.contains('\n')) {
                        view.update(cx, |this, cx| {
                            if let Some(target) = this.now.targets.first() {
                                pages::sources::models(this, &target.environment, id, Some(setting), window, cx);
                            }
                        });
                        return;
                    }
                    let chosen = value.split_once('\n').map_or(Value::Null, |(instance, model)| json!({ "instanceId": instance, "model": model }));
                    view.update(cx, |this, cx| this.set(setting, chosen, cx));
                }, window, cx);
            }));
            let test = (writes_text && !mixed).then(|| pages::sources::test_button(this, &shown.value, cx)).flatten();
            h_flex().gap_2().children(effort).child(model).children(test).into_any_element()
        }
    }
}

/// Why an administrator refuses a permission mode.
fn managed_mode(this: &Settings, mode: &str, cx: &App) -> Option<SharedString> {
    let hub = this.hub.read(cx);
    let order = ["approval-required", "auto-accept-edits", "auto", "full-access"];
    let rank = |mode: &str| order.iter().position(|known| *known == mode);
    this.now.scope.environments.iter().filter_map(|id| hub.remote(id)).find_map(|remote| {
        let most = remote.policy()["limits"]["maxRuntimeMode"].as_str()?;
        (rank(mode) > rank(most)).then(|| format!("Managed by {}", remote.policy()["organization"].as_str().unwrap_or("your organization")).into())
    })
}

fn model_label(this: &Settings, value: &Value, mixed: bool, none: Option<&'static str>, cx: &App) -> String {
    if mixed {
        return "Mixed".into();
    }
    match value["model"].as_str() {
        None => none.unwrap_or("Not set").into(),
        Some(model) => pages::providers::model_name(this, value["instanceId"].as_str().unwrap_or_default(), model, cx),
    }
}

fn text_control(this: &mut Settings, setting: &'static Setting, shown: &Shown, placeholder: &str, is_long: bool, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let text = if shown.is_mixed { String::new() } else { shown.value.as_str().unwrap_or_default().to_owned() };
    let placeholder = if shown.is_mixed && is_long { mixed_instructions() } else if shown.is_mixed { "Mixed" } else { placeholder };
    let field = this.field(&setting.id(), &text, placeholder, is_long, move |this, text, cx| this.set(setting, json!(text), cx), window, cx);
    let disabled = shown.lock.is_some();
    match field {
        Text::Line(state) => div().w(px(if setting.key == "addProjectBaseDirectory" { 288. } else { 232. })).max_w_full().child(Input::new(&state).small().min_h(px(28.)).disabled(disabled).aria_label(setting.title)).into_any_element(),
        Text::Lines(state) => div().w_full().max_w(px(672.)).child(Textarea::new(&state).disabled(disabled).aria_label(setting.title)).into_any_element(),
    }
}

fn days(this: &mut Settings, setting: &'static Setting, shown: &Shown, (min, max, default): (i64, i64, i64), window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let disabled = shown.lock.is_some();
    let is_on = !shown.is_mixed && !shown.value.is_null();
    let id = setting.id();
    let field = is_on.then(|| {
        let saved = shown.value.as_i64().unwrap_or(default).to_string();
        let key = id.clone();
        number(this, &id, &saved, (min, max), move |this, days, cx| {
            this.set(setting, json!(days), cx);
            if let Some(field) = this.fields.get_mut(&key) {
                field.shown = days.to_string();
            }
        }, disabled, format!("{} in days", setting.title), window, cx)
    });
    let colors = cx.theme().colors;
    let words = |text: &'static str| div().text_xs().text_color(colors.muted_foreground).child(text);
    h_flex()
        .gap_2()
        .map(|line| match field {
            Some(field) => line.child(field).child(words("days")),
            None => line.child(words(if shown.is_mixed { "Mixed" } else { "Off" })),
        })
        .child(Switch::new(ElementId::Name(format!("switch-{id}").into())).checked(is_on).disabled(disabled).accessibility_label(setting.title).on_click(cx.listener(move |this, on: &bool, _, cx| {
            this.fields.remove(&setting.id());
            this.set(setting, if *on { json!(default) } else { Value::Null }, cx);
        })))
        .into_any_element()
}

/// A field for a whole number, saved when it is left.
#[allow(clippy::too_many_arguments)]
pub fn number(this: &mut Settings, id: &str, saved: &str, (min, max): (i64, i64), save: impl Fn(&mut Settings, i64, &mut Context<Settings>) + 'static, disabled: bool, name: String, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let key = id.to_owned();
    let field = this.field(id, saved, "", false, move |this, text, cx| match text.parse::<i64>() {
        Ok(value) => save(this, value.clamp(min, max), cx),
        // Shows the saved number again.
        Err(_) => drop(this.fields.remove(&key)),
    }, window, cx);
    match field {
        Text::Line(state) => div().w(px(72.)).child(Input::new(&state).small().min_h(px(28.)).disabled(disabled).aria_label(name)).into_any_element(),
        Text::Lines(_) => div().into_any_element(),
    }
}
