use super::*;
use crate::{forge::api::ask, live::{Live, SideStart}};
use rs3_core::composer::{self as logic, CommandItem, Kind};
use serde_json::{Value, json};
use std::{collections::{HashMap, HashSet}, time::{Duration, Instant}};

mod commands;
mod lookup;
mod secret;

pub(super) struct Suggestions {
    live: Entity<Live>,
    pub fresh: HashSet<SharedString>,
    /// The last message each thread sent with a fresh session, to arm it again if the message comes back.
    pub fresh_sent: HashMap<SharedString, SharedString>,
    catalog: lookup::Catalog,
    pub lookup: Option<Task<()>>,
    securing: HashSet<SharedString>,
}

impl Suggestions {
    pub fn new(live: Entity<Live>) -> Self {
        Self { live, fresh: HashSet::new(), fresh_sent: HashMap::new(), catalog: Default::default(), lookup: None, securing: HashSet::new() }
    }

    pub fn reset(&mut self) {
        self.lookup = None;
        self.catalog = Default::default();
    }
}

pub(super) struct Menu {
    at: Pos,
    pub rows: Vec<Row>,
    pub chosen: usize,
    kind: Kind,
    empty: SharedString,
    pub waiting_for_files: bool,
    scroll: UniformListScrollHandle,
}

enum Action {
    Insert(String),
    Record(Value),
    Builtin(String),
    Expand(String),
}

pub(super) struct Row {
    label: SharedString,
    detail: SharedString,
    icon: IconName,
    action: Action,
}

impl Row {
    fn new(label: impl Into<SharedString>, detail: impl Into<SharedString>, icon: IconName, action: Action) -> Self {
        Self { label: label.into(), detail: detail.into(), icon, action }
    }
}

impl Composer {
    pub(super) fn live(&self) -> &Entity<Live> { &self.suggestions.live }

    pub(super) fn provider_changed(&mut self, cx: &mut Context<Self>) {
        if self.menu.is_some() { self.update_menu(cx); }
        // Sent messages show the names of skills too, so this cannot wait for the menu.
        if !self.thread.is_empty() { self.catalog(cx); }
        cx.notify();
    }

    pub(super) fn update_menu(&mut self, cx: &mut Context<Self>) {
        self.suggestions.lookup = None;
        self.menu = None;
        cx.notify();
        let draft = &self.input.read(cx).draft;
        if !draft.selection.is_empty() || draft.in_code() || draft.composing.is_some() { return; }
        let caret = draft.selection.head;
        let text = &draft.blocks[caret.block].inline.text;
        let Some(hit) = logic::trigger(text, caret.at).filter(|hit| !hit.query.contains(CHIP)) else { return };
        let (kind, query, expand) = (hit.kind, hit.query.to_owned(), text[hit.start..].starts_with(':'));
        let at = Pos { at: hit.start, ..caret };
        let start = kind == Kind::Slash && {
            let written = write(&draft.blocks);
            written.value[..written.offset(at)].trim().is_empty()
        };
        let mut menu = Menu { at, kind, rows: vec![], waiting_for_files: false, chosen: 0, scroll: UniformListScrollHandle::new(), empty: "".into() };
        match kind {
            Kind::Slash | Kind::Skill => self.command_rows(&mut menu, &query, start, expand, cx),
            Kind::Path => self.mentions(&mut menu, &query, cx),
            Kind::Request => self.merge_requests(&mut menu, query, cx),
        }
        self.menu = Some(menu);
    }

    fn replace(&self, at: Pos, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.act(cx, |draft| {
                draft.finish_composing();
                let written = write(&draft.blocks);
                let (start, end) = (written.offset(at), written.offset(draft.selection.head));
                let space = (text.ends_with(' ') && written.value[end..].starts_with(' ')) as usize;
                draft.replace_markdown(start..end + space, text, start + text.len());
            });
        });
    }

    pub(super) fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut menu) = self.menu.take() else { return };
        if menu.chosen >= menu.rows.len() { return; }
        let row = menu.rows.swap_remove(menu.chosen);
        self.suggestions.lookup = None;
        cx.notify();
        let text = match row.action {
            Action::Insert(text) => text,
            Action::Record(record) => self.live().update(cx, |live, _| live.keep_record(record, &row.label)),
            Action::Builtin(name) => return self.builtin(&name, menu.at, window, cx),
            Action::Expand(path) => return self.expand(path, menu.at, window, cx),
        };
        self.replace(menu.at, &format!("{text} "), window, cx);
    }

    pub(super) fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu {
            let count = menu.rows.len();
            menu.chosen = match by {
                isize::MIN => 0,
                isize::MAX => count - 1,
                _ => (menu.chosen as isize + by).rem_euclid(count as isize) as usize,
            };
            menu.scroll.scroll_to_item(menu.chosen, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    pub(super) fn render_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let colors = cx.theme().colors;
        let name = match menu.kind { Kind::Path => "Mentions", Kind::Request => "Merge requests", Kind::Slash => "Commands", Kind::Skill => "Skills" };
        let frame = v_flex().id("mentions").test_support().role(Role::ListBox).aria_label(name)
            .absolute().bottom_full().left_0().right_0().mb_1().p_1().rounded(px(12.)).border_1().border_color(colors.border).bg(colors.popover).shadow_md().occlude()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default());
        if menu.rows.is_empty() {
            return Some(frame.child(div().px_3().py_2().text_xs().text_color(colors.muted_foreground).child(menu.empty.clone())).into_any_element());
        }
        let room = (f32::from(crate::titlebar::room(window).height) * 0.4 / 32.).floor().max(1.) as usize;
        let height = px(32. * menu.rows.len().min(MENU_ROWS).min(room) as f32);
        let rows = uniform_list("suggestions", menu.rows.len(), cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
            let Some(menu) = &this.menu else { return vec![] };
            range.filter_map(|index| {
                let row = menu.rows.get(index)?;
                Some(h_flex().w_full().id(("mention", index)).role(Role::ListBoxOption).aria_label(row.label.clone()).aria_selected(index == menu.chosen)
                    .gap_2().px_2().h(px(32.)).rounded(px(8.)).text_sm().cursor_pointer()
                    .when(index == menu.chosen, |row| row.bg(colors.accent)).hover(|row| row.bg(colors.accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(menu) = &mut this.menu { menu.chosen = index; }
                        this.choose(window, cx);
                    }))
                    .child(Icon::new(row.icon.clone()).size_4().text_color(colors.muted_foreground))
                    .child(div().max_w(relative(0.65)).truncate().child(row.label.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(colors.muted_foreground).child(row.detail.clone())))
            }).collect::<Vec<_>>()
        }));
        Some(frame.child(rows.track_scroll(&menu.scroll).w_full().h(height)).into_any_element())
    }
}

/// Only the display copy gets links. Copy, edit and resend keep the prompt the user wrote.
pub(crate) fn sent_skills<'a>(text: &'a str, known: &HashSet<String>) -> std::borrow::Cow<'a, str> {
    let mut result = String::new();
    let (mut end, mut scanned, mut ticks) = (0, 0, 0);
    for range in logic::skill_ranges(text, false) {
        ticks += text[scanned..range.start].matches('`').count();
        scanned = range.end;
        let name = &text[range.clone()];
        if ticks % 2 != 0 || !known.contains(name.trim_start_matches(|c: char| !c.is_ascii_alphanumeric())) { continue; }
        result.push_str(&text[end..range.start]);
        result.push_str(&format!("[{name}](rs3-context://v1/skill/{})", &name[name.chars().next().unwrap().len_utf8()..]));
        end = range.end;
    }
    if end == 0 { return text.into(); }
    result.push_str(&text[end..]);
    result.into()
}
