//! Settings: what this device and the environments do, page by page. `table` lists the plain
//! settings; `pages` holds what needs more than a row. Drawn over the rest of the window.
pub mod dialogs;
mod hub;
mod inherit;
pub mod look;
mod pages;
pub use pages::keybindings::capture;
pub mod palette;
mod picker;
mod rows;
mod rpc;
mod table;
pub mod themes;
mod time;
#[cfg(test)]
mod tests;

pub use pages::appearance::apply as apply_look;
pub use table::Page;

use crate::live::{Live, Notice};
use gpui_kit::{
    assets::{IconName, icon_assets},
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState, TextareaState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use hub::Hub;
use rs3_core::settings::{
    scope::{self, Checkout, Choice, Group, Known, Scope},
    scoped::{self, Change, Target},
    search,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use table::{NAVIGATION, PageInfo, pages as all_pages, Reach, SETTINGS, Setting, info};

icon_assets!(pub Icons, [
    Archive, ArrowDown, ArrowUp, Bot, CalendarClock, Check, ChevronDown, ChevronRight, Copy, ExternalLink, FileDiff, FlaskConical, FolderTree, GitBranch, Info, Keyboard, Laptop, Layers, Lock, MessageSquareText, MessagesSquare,
    Monitor, Moon, Paintbrush, Palette, PanelsTopLeft, Pencil, Play, Plug, Plus, RefreshCw, RotateCcw, Search, Server, Settings, Settings2, ShieldCheck, Sun, Trash, TriangleAlert, Undo2, Wrench, X
]);

actions!(settings, [FindSetting, CloseSettings, NextResult, PreviousResult, OpenResult]);

const NAV_WIDTH: f32 = 240.;
/// The navigation in a narrow window, where it shows only icons.
const RAIL_WIDTH: f32 = 56.;
const CONTENT_WIDTH: f32 = 848.;
const NARROW: f32 = 768.;

pub fn init(cx: &mut App) {
    crate::keys::local("settings:FindSetting", "mod+f", "Settings", FindSetting, cx);
    crate::keys::local("settings:CloseSettings", "escape", "Settings", CloseSettings, cx);
    crate::keys::local("settings:NextResult", "arrowdown", "SettingsSearch", NextResult, cx);
    crate::keys::local("settings:PreviousResult", "arrowup", "SettingsSearch", PreviousResult, cx);
    crate::keys::local("settings:OpenResult", "enter", "SettingsSearch", OpenResult, cx);
    picker::init(cx);
}

pub enum Event {
    Close,
    /// Shows a thread, after closing.
    OpenThread(SharedString),
    AddEnvironment,
    /// Asks first.
    RemoveEnvironment(SharedString),
}

/// What the current page is about.
struct Current {
    scope: Scope,
    environments: Vec<scoped::Environment>,
    targets: Vec<Target>,
    groups: Vec<Group>,
    known: Vec<Known>,
}

/// A text field whose text is saved when it is left.
struct Field {
    text: Text,
    /// The saved value it was last given.
    shown: String,
    _subscription: Subscription,
}

#[derive(Clone)]
enum Text {
    Line(Entity<InputState>),
    Lines(Entity<TextareaState>),
}

#[derive(Clone, Copy)]
enum Found {
    Page(&'static PageInfo),
    Setting(&'static Setting),
}

pub struct Settings {
    hub: Entity<Hub>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    page: Page,
    choice: Choice,
    now: Current,
    search: Entity<InputState>,
    found: Vec<Found>,
    /// The search result Enter opens.
    marked: usize,
    /// The setting a search led to.
    sought: Option<String>,
    fields: HashMap<String, Field>,
    /// Folds and details the user opened.
    open: HashSet<String>,
    /// Each checkout's rs3.json, once read. Null where there is none.
    files: HashMap<String, Value>,
    asked_files: HashSet<String>,
    /// The settings in each part of the page, to scroll to one.
    blocks: Vec<Vec<String>>,
    /// How many parts stand above them.
    blocks_from: usize,
    /// On a narrow window: the whole navigation over the page.
    shows_nav: bool,
    pages: pages::State,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Event> for Settings {}

impl Focusable for Settings {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Settings {
    pub fn new(live: Entity<Live>, page: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<crate::preferences::Current>(|_,cx|cx.notify()).detach();
        let hub = cx.new(|cx| Hub::new(live, cx));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let subscriptions = vec![
            cx.observe_in(&hub, window, |this, _, window, cx| this.refresh(window, cx)),
            cx.subscribe_in(&hub, window, |this, _, event, window, cx| match event {
                hub::Event::Refused => this.forget_drafts(window, cx),
            }),
            cx.subscribe_in(&search, window, |this, _, event, _, cx| if matches!(event, InputEvent::Change) {
                this.find(cx);
            }),
        ];
        let empty = Scope { kind: Ok(scope::Kind::All), label: String::new(), checkouts: vec![], environments: vec![] };
        let mut this = Self {
            hub,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            page,
            choice: Choice::default(),
            now: Current { scope: empty, environments: vec![], targets: vec![], groups: vec![], known: vec![] },
            search,
            found: vec![],
            marked: 0,
            sought: None,
            fields: HashMap::new(),
            open: HashSet::new(),
            files: HashMap::new(),
            asked_files: HashSet::new(),
            blocks: vec![],
            blocks_from: 0,
            shows_nav: false,
            pages: pages::State::default(),
            _subscriptions: subscriptions,
        };
        this.refresh(window, cx);
        this
    }

    pub fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if page != self.page {
            self.page = page;
            self.scroll.set_offset(point(px(0.), px(0.)));
            self.fields.clear();
            self.pages.leave();
        }
        self.sought = None;
        self.shows_nav = false;
        self.refresh(window, cx);
    }

    pub fn select_project(&mut self, project: &str, window: &mut Window, cx: &mut Context<Self>) {
        let group = self.now.groups.iter().find(|group| group.checkouts.iter().any(|checkout| crate::model::split(project) == (&checkout.environment, &checkout.project)));
        if let Some(group) = group {
            self.choose(Choice { project: Some(group.key.clone()), ..Choice::default() }, window, cx);
        }
    }

    fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        self.choice = choice;
        self.fields.clear();
        self.pages.leave();
        self.refresh(window, cx);
    }

    fn reach(&self) -> Reach {
        info(self.page).reach
    }

    /// Works out again what the page shows, after its scope or the settings changed.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let environments = hub.environments();
        let known: Vec<Known> = hub.remotes.iter().map(|remote| Known { id: remote.id.clone(), label: remote.label.to_string(), address: remote.address.to_string() }).collect();
        let groups = self.groups(cx);
        let choice = match self.reach() {
            Reach::Device => Choice::default(),
            _ if !self.page.has_projects() => Choice { environment: self.choice.environment.clone(), ..Choice::default() },
            _ => self.choice.clone(),
        };
        let mut scope = scope::resolve(&choice, &groups, &known);
        if self.reach() == Reach::One {
            let connected: Vec<String> = environments.iter().filter(|environment| environment.is_connected).map(|environment| environment.id.clone()).collect();
            scope = scope::resolve(&scope::single(&choice, &scope, &connected), &groups, &known);
        }
        self.read_files(&scope, cx);
        let targets = scoped::targets(&scope, &environments, &self.files);
        self.now = Current { scope, environments, targets, groups, known };
        self.sync_fields(window, cx);
        pages::refresh(self, window, cx);
        cx.notify();
    }

    /// Projects of one repository or shared folder together, as the thread list groups them.
    fn groups(&self, cx: &App) -> Vec<Group> {
        let hub = self.hub.read(cx);
        let live = hub.live.read(cx);
        let separate = hub.client("sidebarProjectGroupingMode") == "separate";
        let mut groups: Vec<Group> = Vec::new();
        for remote in &hub.remotes {
            for project in live.project_shells(&remote.id) {
                let text = |value: &Value| value.as_str().map(str::to_owned);
                let checkout = Checkout { environment: remote.id.clone(), project: text(&project["id"]).unwrap_or_default(), root: text(&project["workspaceRoot"]).unwrap_or_default() };
                let identity = &project["repositoryIdentity"];
                let shared = text(&identity["origin"]["canonicalKey"]).or_else(|| text(&identity["canonicalKey"])).or_else(|| text(&project["sharedId"]).map(|id| format!("shared:{id}"))).filter(|_| !separate);
                let key = shared.unwrap_or_else(|| checkout.key());
                let is_archived = !project["archivedAt"].is_null();
                let name = text(&project["title"]).unwrap_or_default();
                match groups.iter_mut().find(|group| group.key == key) {
                    Some(group) => {
                        group.checkouts.push(checkout);
                        group.is_archived &= is_archived;
                    }
                    None => groups.push(Group { key, name, checkouts: vec![checkout], is_archived }),
                }
            }
        }
        groups
    }

    /// A project's page shows what its rs3.json sets, so that is read once.
    fn read_files(&mut self, scope: &Scope, cx: &mut Context<Self>) {
        for checkout in scope.checkouts.iter().filter(|_| scope.is_project()) {
            let key = checkout.key();
            let is_connected = self.hub.read(cx).remote(&checkout.environment).is_some_and(hub::Remote::is_connected);
            if !is_connected || !self.asked_files.insert(key.clone()) {
                continue;
            }
            let read = self.hub.read(cx).call::<rpc::ReadFile>(&checkout.environment, json!({ "cwd": checkout.root, "relativePath": "rs3.json", "allowMissing": true }), cx);
            cx.spawn(async move |this, cx| {
                let file = read.await.ok().filter(|file| file["exists"] != false);
                let parsed = file.and_then(|file| serde_json::from_str::<Value>(file["contents"].as_str()?).ok()).filter(Value::is_object);
                let _ = this.update(cx, |this, cx| {
                    this.files.insert(key, parsed.unwrap_or_default());
                    this.now.targets = scoped::targets(&this.now.scope, &this.now.environments, &this.files);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn save(&mut self, change: Change, cx: &mut Context<Self>) {
        let (scope, is_device_page) = (self.now.scope.clone(), self.reach() == Reach::Device);
        self.hub.update(cx, |hub, cx| hub.save(&scope, change, is_device_page, cx));
    }

    fn tell(&self, notice: Notice, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.tell(notice, cx));
    }

    /// The one environment of a page that shows one.
    fn single(&self) -> Option<String> {
        self.now.scope.environments.first().cloned()
    }

    fn fold(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.open.remove(id) {
            self.open.insert(id.to_owned());
        }
        cx.notify();
    }

    // Text fields

    /// The field of a setting, made on first use and given the saved value whenever that changes.
    fn field(&mut self, id: &str, value: &str, placeholder: &str, is_long: bool, save: impl Fn(&mut Self, String, &mut Context<Self>) + 'static, window: &mut Window, cx: &mut Context<Self>) -> Text {
        if let Some(field) = self.fields.get(id) {
            return field.text.clone();
        }
        let (value, placeholder) = (value.to_owned(), placeholder.to_owned());
        let key = id.to_owned();
        let heard = move |this: &mut Self, text: String, cx: &mut Context<Self>| {
            let Some(field) = this.fields.get_mut(&key) else { return };
            if text != field.shown {
                field.shown = text.clone();
                save(this, text, cx);
            }
        };
        let (text, subscription) = if is_long {
            let state = cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 12).placeholder(placeholder).default_value(value.clone()));
            let subscription = cx.subscribe(&state, move |this, state, event, cx| if matches!(event, InputEvent::Blur) {
                heard(this, state.read(cx).value().trim().to_owned(), cx);
            });
            (Text::Lines(state), subscription)
        } else {
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value.clone()));
            let subscription = cx.subscribe(&state, move |this, state, event, cx| if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                heard(this, state.read(cx).value().trim().to_owned(), cx);
            });
            (Text::Line(state), subscription)
        };
        self.fields.insert(id.to_owned(), Field { text: text.clone(), shown: value, _subscription: subscription });
        text
    }

    /// Gives fields of plain settings the saved value, unless someone is typing in them.
    fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for setting in SETTINGS.iter().filter(|setting| setting.page == self.page) {
            let id = setting.id();
            if !self.fields.contains_key(&id) {
                continue;
            }
            let value = self.shown_text(setting, cx);
            let Some(field) = self.fields.get_mut(&id).filter(|field| field.shown != value) else { continue };
            let is_typing = match &field.text {
                Text::Line(state) => state.focus_handle(cx).is_focused(window),
                Text::Lines(state) => state.focus_handle(cx).is_focused(window),
            };
            if !is_typing {
                field.shown = value.clone();
                match &field.text {
                    Text::Line(state) => state.update(cx, |state, cx| state.set_value(value, window, cx)),
                    Text::Lines(state) => state.update(cx, |state, cx| state.set_value(value, window, cx)),
                }
            }
        }
    }

    /// A refused save leaves drafts that look saved, so the fields start over.
    fn forget_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fields.clear();
        self.refresh(window, cx);
    }

    // Search

    fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_string();
        let has_tools = self.has_tools(cx);
        let pages = all_pages().filter(|info| info.page != Page::Tools || has_tools).map(Found::Page);
        let settings = SETTINGS.iter().filter(|setting| setting.is_read() && (setting.key != "deleteOldToolCalls" || rows::is_shown(self, setting, cx))).map(Found::Setting);
        let all: Vec<Found> = settings.chain(pages).collect();
        let entries: Vec<_> = all
            .iter()
            .map(|found| match found {
                Found::Page(page) => search::Entry { title: page.title, page: "", terms: page.terms, is_secondary: false },
                Found::Setting(setting) => search::Entry { title: setting.title, page: info(setting.page).title, terms: setting.terms, is_secondary: false },
            })
            .collect();
        self.found = search::search(&query, &entries).into_iter().map(|index| all[index]).collect();
        self.marked = 0;
        cx.notify();
    }

    /// As the web app decides it: the MCP gateway is on somewhere, or there is something to switch back on.
    fn has_tools(&self, cx: &App) -> bool {
        self.hub.read(cx).remotes.iter().any(|remote| {
            let settings = remote.config("settings");
            settings["mcpGatewayEnabled"] == true || settings["disabledAgentMcpServers"].as_array().is_some_and(|held| !held.is_empty()) || settings["mcpServers"].as_object().is_some_and(|held| !held.is_empty())
        })
    }

    fn start_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shows_nav = true;
        self.search.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn is_searching(&self, cx: &App) -> bool {
        !self.search.read(cx).value().trim().is_empty()
    }

    fn open_found(&mut self, found: Found, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.set_value("", window, cx));
        self.found.clear();
        match found {
            Found::Page(page) => self.show(page.page, window, cx),
            Found::Setting(setting) => {
                self.show(setting.page, window, cx);
                if setting.is_advanced {
                    self.open.insert(format!("advanced {}", setting.section));
                }
                self.sought = Some(if setting.key == "boringSidebarMultilineRows" { "boringSidebarEnabled".into() } else { setting.id() });
                // The row has to be laid out before it can be scrolled to.
                cx.on_next_frame(window, |this, window, cx| {
                    cx.on_next_frame(window, |this, _, cx| this.seek(cx));
                    this.seek(cx);
                });
            }
        }
        self.focus.focus(window, cx);
    }

    fn seek(&mut self, cx: &mut Context<Self>) {
        let Some(sought) = &self.sought else { return };
        if let Some(index) = self.blocks.iter().position(|ids| ids.contains(sought)) {
            self.scroll.scroll_to_item(index + self.blocks_from);
            cx.notify();
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_searching(cx) {
            self.search.update(cx, |search, cx| search.set_value("", window, cx));
            self.find(cx);
            return;
        }
        if self.shows_nav && crate::titlebar::room(window).width < px(NARROW) {
            self.shows_nav = false;
            self.focus.focus(window, cx);
            return cx.notify();
        }
        self.leave(window, cx);
    }

    pub fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Leaving a field is what saves it.
        self.focus.focus(window, cx);
        cx.defer_in(window, |_, _, cx| cx.emit(Event::Close));
    }

    // Drawing

    /// `is_rail`: only the icons, for a narrow window.
    fn render_nav(&self, is_rail: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let colors = cx.theme().colors;
        let muted = crate::theme::look(cx).sidebar_muted.opacity(0.8);
        let lit = if cx.theme().is_dark() { colors.muted } else { colors.background.blend(white()) };
        let entry = |id: SharedString, icon: IconName, title: SharedString, second: Option<SharedString>, active: bool| {
            let color = if active { colors.sidebar_foreground } else { muted };
            let name = if second.is_some() { colors.sidebar_foreground } else { color };
            Button::new(ElementId::Name(id))
                .ghost()
                .small()
                .w_full()
                .h(px(if second.is_some() { 40. } else { 32. }))
                .px(px(10.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .when(active, |entry| entry.bg(lit))
                .selected(active)
                .accessibility_label(second.as_ref().map_or(title.clone(), |second| format!("{title}, {second}").into()))
                .when(is_rail, |entry| entry.tooltip(title.clone()))
                .child(
                    h_flex().w_full().gap_2().child(Icon::new(icon).size_4().flex_none().text_color(color)).when(!is_rail, |line| line.child(
                        v_flex().flex_1().min_w_0().items_start().text_sm().child(div().max_w_full().truncate().text_color(name).child(title)).children(second.map(|second| div().max_w_full().truncate().text_size(px(11.)).line_height(px(16.)).text_color(muted).child(second))),
                    )),
                )
        };
        let list = if self.is_searching(cx) && self.found.is_empty() {
            div().id("no-settings").role(Role::Status).aria_label("No settings found").px_2().py_6().text_xs().text_center().text_color(muted).child("No settings found").into_any_element()
        } else if self.is_searching(cx) {
            let items = self.found.iter().enumerate().map(|(index, found)| {
                let (icon, title, page) = match found {
                    Found::Page(page) => (page.icon.clone(), page.title, page.title),
                    Found::Setting(setting) => (info(setting.page).icon.clone(), setting.title, info(setting.page).title),
                };
                let found = *found;
                entry(format!("found-{index}").into(), icon, title.into(), Some(page.into()), index == self.marked).on_click(cx.listener(move |this, _, window, cx| this.open_found(found, window, cx)))
            });
            v_flex().gap_1().children(items).into_any_element()
        } else {
            let (lit, has_tools) = (self.page.entry(), self.has_tools(cx));
            let groups = NAVIGATION.iter().enumerate().map(|(index, (title, pages))| {
                let entries = pages.iter().filter(|page| page.page != Page::Tools || has_tools).map(|page| {
                    let id = page.page;
                    entry(format!("page-{}", page.path).into(), page.icon.clone(), page.title.into(), None, id == lit).on_click(cx.listener(move |this, _, window, cx| this.show(id, window, cx)))
                });
                let heading = (!is_rail && !["Preferences", "More"].contains(title)).then(|| div().px_2().text_xs().line_height(px(16.)).font_weight(FontWeight::MEDIUM).text_color(muted).child(*title));
                v_flex().id(*title).role(Role::Group).aria_label(*title).gap_1().when(is_rail && index > 0, |group| group.pt_4().border_t_1().border_color(colors.sidebar_border)).children(heading).children(entries)
            });
            v_flex().gap_4().children(groups).into_any_element()
        };
        let field = h_flex()
            .key_context("SettingsSearch")
            .h(px(32.))
            .px_2()
            .gap_2()
            .rounded(px(6.))
            .hover(|field| field.bg(colors.accent))
            .child(Icon::new(IconName::Search).size_4().flex_none().text_color(muted))
            .child(div().flex_1().min_w_0().child(Input::new(&self.search).appearance(false).small().p_0().font_weight(FontWeight::MEDIUM).aria_label("Search settings")))
            .child(if self.is_searching(cx) {
                Button::new("clear-search").ghost().xsmall().icon(IconName::X).accessibility_label("Clear settings search").on_click(cx.listener(|this, _, window, cx| {
                    this.close(window, cx);
                    this.search.focus_handle(cx).focus(window, cx);
                })).into_any_element()
            } else {
                look::key("/", cx).into_any_element()
            });
        let find = is_rail.then(|| entry("open-search".into(), IconName::Search, "Search settings".into(), None, false).on_click(cx.listener(|this, _, window, cx| this.start_search(window, cx))));
        v_flex()
            .id("settings-nav")
            .role(Role::Navigation)
            .aria_label("Settings sections")
            .size_full()
            .bg(look::side(cx))
            .border_r_1()
            .border_color(colors.border)
            .child(div().p_2().flex_none().map(|top| match find {
                Some(find) => top.child(find),
                None => top.child(field),
            }))
            .child(div().id("settings-nav-list").flex_1().min_h_0().overflow_y_scroll().px_2().pb_2().when(is_rail, |list| list.pt_2()).child(list))
    }

    fn render_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let page = info(self.page);
        let sentence = self.render_scope(cx);
        let unavailable = self.now.scope.kind.err();
        let rows = if unavailable.is_some() { vec![] } else { rows::render(self, window, cx) };
        let note = |text: String| div().id("settings-note").role(Role::Status).aria_label(text.clone()).px_4().text_sm().text_color(colors.muted_foreground).child(text).into_any_element();
        let mut content: Vec<AnyElement> = rows;
        if let Some(why) = unavailable {
            content.push(note(why.into()));
        } else if page.reach != Reach::Device && self.now.known.is_empty() {
            content.push(note("Add an environment to change its settings.".into()));
        }
        // The sentence stands above the parts that a search scrolls to.
        self.blocks_from = usize::from(sentence.is_some());
        let parts = sentence.into_iter().chain(content);
        v_flex()
            .id("settings-main")
            .role(Role::Main)
            .aria_label(page.title)
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                h_flex()
                    .h(px(48.))
                    .flex_none()
                    .pl_5()
                    .pr_2()
                    .gap_3()
                    .border_b_1()
                    .border_color(colors.border)
                    .child(look::crumb("Settings", false, cx).flex_none())
                    .child(look::slash(cx))
                    .child(look::crumb(page.title, true, cx).id("settings-title").role(Role::Heading).aria_level(1).aria_label(page.title).flex_1())
                    .child(h_flex().flex_none().gap_1().children(pages::header(self, cx)).child(look::icon_button("settings-close", IconName::X, "Close").on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))))),
            )
            .child(
                div().id("settings-content").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).px_6().children(parts.enumerate().map(|(index, part)| div().w_full().max_w(px(CONTENT_WIDTH)).mx_auto().pt(px(if index == 0 { 24. } else { 32. })).child(part))).child(div().h(px(48.)).flex_none()),
            )
            .into_any_element()
    }

    /// "Applying settings for All projects across All environments", with a menu for each part.
    fn render_scope(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.reach() == Reach::Device {
            return None;
        }
        let colors = cx.theme().colors;
        let one = self.reach() == Reach::One;
        let group = self.now.groups.iter().find(|group| Some(&group.key) == self.choice.project.as_ref());
        let chosen = if one { self.single() } else { self.choice.environment.clone() };
        let environment = self.now.known.iter().find(|known| Some(&known.id) == chosen.as_ref());
        let checkouts = group.map(|group| scope::checkout_choices(group, &self.choice)).unwrap_or_default();
        let has_projects = self.page.has_projects();
        let view = cx.entity();
        let menu = |id: &'static str, what: &'static str, label: String, options: Vec<picker::Entry>, pick: fn(&Choice, Option<String>) -> Choice, current: Option<String>| {
            let view = view.clone();
            look::pick(id, label.clone(), cx).outline().accessibility_label(format!("{what}: {label}")).on_click(move |_, window, cx| {
                let (view, current) = (view.clone(), current.clone());
                picker::open(what, options.clone(), current, move |value, window, cx| {
                    view.update(cx, |this, cx| {
                        let next = pick(&this.choice, (!value.is_empty()).then_some(value));
                        this.choose(next, window, cx);
                    });
                }, window, cx);
            })
        };
        let on = |text: &'static str| div().flex_none().child(text);
        let mut projects = vec![picker::Entry::new("", "All projects")];
        projects.extend(self.now.groups.iter().filter(|group| !group.is_archived).map(|group| {
            let places: Vec<&str> = group.checkouts.iter().filter_map(|checkout| self.now.known.iter().find(|known| known.id == checkout.environment)).map(|known| known.label.as_str()).collect();
            picker::Entry::new(&group.key, &group.name).second(&places.join(", "))
        }));
        let mut environments = if one { vec![] } else { vec![picker::Entry::new("", "All environments")] };
        environments.extend(self.now.known.iter().map(|known| {
            let (name, second) = scope::names(known, &self.now.known);
            let offline = !self.now.environments.iter().any(|environment| environment.id == known.id && environment.is_connected);
            picker::Entry::new(&known.id, &name).second(&if offline { "Offline".into() } else { second })
        }));
        let project = group.map_or("All projects".to_owned(), |group| group.name.clone());
        let project = if self.choice.project.is_some() && group.is_none() { "Unavailable project".into() } else { project };
        let place = environment.map_or(if chosen.is_some() { "Unavailable environment" } else { "All environments" }.to_owned(), |known| known.label.clone());
        let checkout = (!checkouts.is_empty()).then(|| {
            let mut options = vec![picker::Entry::new("", "All checkouts")];
            options.extend(checkouts.iter().map(|checkout| picker::Entry::new(&checkout.key(), &checkout.root)));
            let label = checkouts.iter().find(|checkout| Some(checkout.key()) == self.choice.checkout).map_or("All checkouts".to_owned(), |checkout| checkout.root.clone());
            menu("scope-checkout", "Checkout", label, options, |choice, checkout| Choice { checkout, ..choice.clone() }, self.choice.checkout.clone())
        });
        let across = if environment.is_some() || self.choice.checkout.is_some() { "on" } else { "across" };
        Some(
            h_flex().id("settings-scope").role(Role::Group).aria_label("Settings scope").flex_wrap().gap_1p5().px_4().text_sm().text_color(colors.muted_foreground).child(on(match (has_projects, one) {
                (true, _) => "Applying settings for",
                (false, true) => "Applying settings on",
                _ => "Applying settings across",
            })).when(has_projects, |line| {
                line.child(menu("scope-project", "Project", project, projects, |choice, project| Choice { project, checkout: None, ..choice.clone() }, self.choice.project.clone())).child(on(if one { "on" } else { across }))
            })
            .child(menu("scope-environment", "Environment", place, environments, |choice, environment| Choice { environment, checkout: None, ..choice.clone() }, chosen))
            .children(checkout.map(|checkout| h_flex().gap_1p5().child(on("in")).child(checkout)))
            .into_any_element(),
        )
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let narrow = crate::titlebar::room(window).width < px(NARROW);
        // The dialog clips to a rectangle, so what lies in its corners is rounded itself.
        let corner = if crate::titlebar::room(window).width < px(640.) { 0. } else { 15. };
        let is_over = narrow && (self.shows_nav || self.is_searching(cx));
        let nav = div().h_full().flex_none().w(px(if narrow { RAIL_WIDTH } else { NAV_WIDTH })).child(self.render_nav(narrow, cx).rounded_l(px(corner)));
        let over = is_over.then(|| div().absolute().inset_0().occlude().child(self.render_nav(false, cx).rounded_l(px(corner))));
        let page = self.render_page(window, cx);
        h_flex()
            .id("settings")
            .key_context("Settings")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .items_start()
            .text_color(colors.foreground)
            .font_family(cx.theme().font_family.clone())
            .on_action(cx.listener(|this, _: &CloseSettings, window, cx| this.close(window, cx)))
            .on_action(cx.listener(|this, _: &FindSetting, window, cx| {
                this.start_search(window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let is_typing = || window.context_stack().iter().any(|context| context.contains("Input"));
                if event.keystroke.key == "/" && !event.keystroke.modifiers.modified() && !is_typing() {
                    cx.stop_propagation();
                    this.start_search(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextResult, _, cx| {
                this.marked = (this.marked + 1) % this.found.len().max(1);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PreviousResult, _, cx| {
                this.marked = this.marked.checked_sub(1).unwrap_or(this.found.len().saturating_sub(1));
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenResult, window, cx| {
                if let Some(found) = this.found.get(this.marked).copied() {
                    this.open_found(found, window, cx);
                }
            }))
            .when(!is_over, |root| root.child(nav))
            .when(is_over, |root| root.child(div().w(px(RAIL_WIDTH)).flex_none()))
            .child(page)
            .children(over)
    }
}
