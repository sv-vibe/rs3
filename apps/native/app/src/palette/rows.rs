//! What the palette can list and what it lists for a query. Ports `CommandPalette.logic.ts`.
use super::Palette;
use crate::sidebar::icon::Mark;
use rs3_core::state::list::Status;
use rs3_core::search::{self, Hint, Message, Query, SECONDARY_LIMIT, Subject, THREAD_LIMIT, Terms, ThreadQuery};
use gpui_kit::{App, Context, SharedString, Window, assets::IconName};
use std::{collections::HashSet, rc::Rc};

type Step = Rc<dyn Fn(&mut Palette, &mut Window, &mut Context<Palette>)>;

#[derive(Clone)]
pub enum Act {
    /// Closes the palette first.
    Run(Rc<dyn Fn(&mut Window, &mut App)>),
    /// Stays in the palette.
    Step(Step),
    /// Lists more.
    Menu(Rc<Vec<Group>>),
}

/// What the second line of a thread names.
pub struct Place {
    pub mark: Option<Mark>,
    pub project: SharedString,
    pub environment: SharedString,
    pub branch: Option<SharedString>,
    pub is_worktree: bool,
    pub is_open: bool,
    pub status: Option<Status>,
}

#[derive(Clone)]
pub struct Item {
    pub value: SharedString,
    pub title: SharedString,
    pub terms: Rc<Terms>,
    pub description: Option<SharedString>,
    /// Shows the description on its own line.
    pub is_tall: bool,
    pub icon: IconName,
    /// A project's own mark, in place of the icon.
    pub mark: Option<Mark>,
    /// Where a thread works. Takes the place of the description on screen.
    pub place: Option<Rc<Place>>,
    /// From here on the title is bold.
    pub strong_from: Option<usize>,
    pub time: Option<SharedString>,
    pub is_disabled: bool,
    /// The choice in use now.
    pub is_current: bool,
    /// The command whose shortcut the row shows.
    pub command: Option<SharedString>,
    /// Listed after the others and without a say in where its group goes.
    pub is_secondary: bool,
    pub thread: Option<Rc<Subject>>,
    pub message: Option<Rc<Message>>,
    pub hint: Option<Hint>,
    pub act: Act,
}

impl Item {
    pub fn new(value: impl Into<SharedString>, title: impl Into<SharedString>, icon: IconName, words: &[&str], act: Act) -> Self {
        let title = title.into();
        let terms = [title.as_ref()].into_iter().chain(words.iter().copied()).map(str::to_owned).collect();
        Self {
            value: value.into(), title, terms: Rc::new(Terms::new(terms)), description: None, is_tall: false, icon, mark: None, place: None, strong_from: None, time: None, is_disabled: false, is_current: false, command: None,
            is_secondary: false, thread: None, message: None, hint: None, act,
        }
    }

    pub fn step(value: impl Into<SharedString>, title: impl Into<SharedString>, icon: IconName, words: &[&str], step: impl Fn(&mut Palette, &mut Window, &mut Context<Palette>) + 'static) -> Self {
        Self::new(value, title, icon, words, Act::Step(Rc::new(step)))
    }

    pub fn run(value: impl Into<SharedString>, title: impl Into<SharedString>, icon: IconName, words: &[&str], run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self::new(value, title, icon, words, Act::Run(Rc::new(run)))
    }

    pub fn described(mut self, description: impl Into<SharedString>, is_tall: bool) -> Self {
        (self.description, self.is_tall) = (Some(description.into()), is_tall);
        self
    }
}

#[derive(Clone)]
pub struct Group {
    pub id: &'static str,
    pub label: SharedString,
    pub items: Vec<Item>,
}

impl Group {
    pub fn new(id: &'static str, label: impl Into<SharedString>, items: Vec<Item>) -> Self {
        Self { id, label: label.into(), items }
    }
}

/// What a search looks through besides the list on screen.
#[derive(Default)]
pub struct Everything<'a> {
    pub root: &'a [Group],
    pub threads: &'a [Item],
    pub projects: &'a [Item],
    pub settings: &'a [Item],
    /// Threads with matching messages, best first, and how many of them are shown.
    pub messages: &'a [Item],
    /// The query the messages were found for.
    pub messages_for: &'a str,
    /// The message that goes above threads matched only by where they live.
    pub lead: Option<&'a str>,
    pub now: f64,
}

/// Lists what matches. In a menu without a match, everything is searched.
pub fn filter(shown: &[Group], typed: &str, in_menu: bool, all: &Everything) -> Vec<Group> {
    let only_actions = !in_menu && typed.starts_with('>');
    let typed = if only_actions { &typed[1..] } else { typed };
    let query = Query::new(typed);
    let is_action = |group: &&Group| !only_actions || group.id == "actions";
    if query.is_empty() {
        return shown.iter().filter(is_action).cloned().collect();
    }
    let everywhere = !in_menu && !only_actions;
    let mut groups: Vec<Group> = shown.iter().filter(is_action).filter(|group| in_menu || group.id != "recent-threads").cloned().collect();
    if everywhere {
        let nested = nested(all.root, &query);
        let more = [("nested-search", "Suggestions", &nested[..]), ("threads-search", "Threads", all.threads), ("projects-search", "Projects", all.projects), ("settings-search", "Settings", all.settings)];
        groups.extend(more.into_iter().filter(|(.., items)| !items.is_empty()).map(|(id, label, items)| Group::new(id, label, items.to_vec())));
    }
    let messages = if everywhere { all.messages } else { &[] };
    let quality = |item: &Item| item.message.as_ref().map_or(0., |message| message.quality);
    let phrases: Vec<&Item> = messages.iter().filter(|item| all.messages_for == typed.trim() && search::is_phrase(quality(item))).collect();
    let is_in_phrase = |item: &Item| phrases.iter().any(|phrase| phrase.value == item.value);
    let thread_query = ThreadQuery::new(typed);
    let sizes: Vec<_> = groups
        .iter()
        .map(|group| {
            let extra = group.items.iter().filter(|item| item.is_secondary).count() + phrases.len();
            (group.items.len(), (group.id == "threads-search").then_some(THREAD_LIMIT + extra))
        })
        .collect();
    let score = |group: usize, item: usize, typos: bool| {
        let item = &groups[group].items[item];
        let mut found = match &item.thread {
            Some(thread) => thread.score(&thread_query, all.now, typos, true),
            None => item.terms.score(&query, typos),
        }?;
        if item.is_secondary {
            found.group_quality = Some(0.);
        }
        Some(found)
    };
    let (ranked, typos) = search::rank(&sizes, score);
    let threads_match = ranked.iter().any(|(group, _)| groups[*group].id == "threads-search");
    let (mut whole_names, mut rest) = (Vec::new(), Vec::new());
    let mut only_by_place = HashSet::new();
    for (at, mut found) in ranked {
        let group = &groups[at];
        let limit = match group.id {
            "threads-search" => THREAD_LIMIT,
            "nested-search" => SECONDARY_LIMIT,
            _ if everywhere && threads_match => SECONDARY_LIMIT,
            _ => usize::MAX,
        };
        found.sort_by_key(|(item, _)| group.items[*item].is_secondary);
        let (mut exact, mut items) = (Vec::new(), Vec::new());
        for (item, found) in found {
            if exact.len() + items.len() >= limit {
                break;
            }
            let item = &group.items[item];
            let is_whole_name = !item.is_secondary && !phrases.is_empty() && search::is_whole_name(found.quality);
            if !is_whole_name && is_in_phrase(item) {
                continue;
            }
            let mut item = item.clone();
            item.hint = item.thread.as_ref().and_then(|thread| thread.explain(&found, &thread_query, typos));
            if found.context_only {
                only_by_place.insert(item.value.clone());
            }
            if is_whole_name { &mut exact } else { &mut items }.push(item);
        }
        if !exact.is_empty() {
            whole_names.push(Group { items: exact, ..group.clone() });
        }
        if !items.is_empty() {
            rest.push(Group { items, ..group.clone() });
        }
    }
    let listed: HashSet<SharedString> = whole_names.iter().chain(&rest).flat_map(|group: &Group| &group.items).map(|item| item.value.clone()).collect();
    let is_new = |item: &&Item| !listed.contains(&item.value);
    let phrases: Vec<Item> = phrases.iter().copied().filter(is_new).cloned().collect();
    let mut others: Vec<Item> = messages.iter().filter(is_new).filter(|item| !phrases.iter().any(|phrase| phrase.value == item.value)).cloned().collect();
    if let Some(threads) = rest.iter_mut().find(|group| group.id == "threads-search")
        && let Some(lead) = others.iter().position(|item| Some(item.value.as_ref()) == all.lead)
        && let Some(at) = threads.items.iter().position(|item| only_by_place.contains(&item.value))
    {
        threads.items.insert(at, others.remove(lead));
    }
    let in_messages = |id, items: Vec<Item>| (!items.is_empty()).then(|| Group::new(id, "In messages", items));
    whole_names.into_iter().chain(in_messages("threads-message-phrases", phrases)).chain(rest).chain(in_messages("threads-messages", others)).collect()
}

/// A search in a menu, or everywhere when the menu has nothing.
pub fn find(shown: &[Group], typed: &str, in_menu: bool, all: &Everything) -> Vec<Group> {
    let found = filter(shown, typed, in_menu, all);
    if in_menu && found.is_empty() && !typed.trim().is_empty() { filter(all.root, typed, false, all) } else { found }
}

/// Every choice in a menu as one row, such as "New thread in rs3" or "Change appearance: Dark".
fn nested(root: &[Group], query: &Query) -> Vec<Item> {
    let items = || root.iter().filter(|group| group.id == "actions").flat_map(|group| &group.items);
    let names: HashSet<&SharedString> = items().map(|item| &item.title).collect();
    let mut nested = Vec::new();
    for menu in items() {
        let Act::Menu(groups) = &menu.act else { continue };
        let stem = menu.title.strip_suffix("...").or(menu.title.strip_suffix('…')).unwrap_or(&menu.title);
        // A query that only names the menu wants the menu itself.
        if Query::new(stem).text.starts_with(&query.text) {
            continue;
        }
        let prefix = if stem.len() == menu.title.len() { format!("{stem}: ") } else { format!("{} ", stem.trim_end()) };
        for choice in groups.iter().flat_map(|group| &group.items).filter(|choice| !matches!(choice.act, Act::Menu(_))) {
            let title = SharedString::from(format!("{prefix}{}", choice.title));
            if !names.contains(&title) {
                nested.push(Item { terms: Rc::new(Terms::new(vec![title.to_string()])), title, ..choice.clone() });
            }
        }
    }
    nested
}
