//! The terminals of one thread in their groups, as the web app's `terminalUiStateStore.ts` keeps them.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};

pub const MOST_PER_GROUP: usize = 4;
const HEIGHT: f32 = 280.;
const FIRST: &str = "term-1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Split {
    /// Side by side.
    #[default]
    Horizontal,
    /// Stacked.
    Vertical,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Group {
    pub id: String,
    pub terminal_ids: Vec<String>,
    pub split_direction: Split,
}

/// Every method leaves it consistent: each terminal is in one group, and the active ones exist.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Layout {
    #[serde(rename = "terminalOpen")]
    pub is_open: bool,
    #[serde(rename = "terminalHeight")]
    pub height: f32,
    pub terminal_ids: Vec<String>,
    #[serde(rename = "activeTerminalId")]
    pub active: String,
    #[serde(rename = "terminalGroups")]
    pub groups: Vec<Group>,
    #[serde(rename = "activeTerminalGroupId")]
    pub active_group: String,
}

impl Default for Layout {
    fn default() -> Self {
        Self { is_open: false, height: HEIGHT, terminal_ids: vec![], active: String::new(), groups: vec![], active_group: String::new() }
    }
}

fn unique(ids: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.iter().map(|id| id.trim()).filter(|id| !id.is_empty() && seen.insert(*id)).map(str::to_owned).collect()
}

fn fresh(base: String, used: &mut HashSet<String>) -> String {
    let mut id = base.clone();
    let mut index = 2;
    while !used.insert(id.clone()) {
        id = format!("{base}-{index}");
        index += 1;
    }
    id
}

impl Layout {
    /// Puts a loaded or changed layout in order.
    pub fn normalize(&mut self) {
        self.terminal_ids = unique(&self.terminal_ids);
        let mut assigned = HashSet::new();
        let mut used = HashSet::new();
        let mut groups = Vec::new();
        for group in std::mem::take(&mut self.groups) {
            let ids: Vec<_> = unique(&group.terminal_ids).into_iter().filter(|id| self.terminal_ids.contains(id) && !assigned.contains(id)).collect();
            let Some(first) = ids.first() else { continue };
            let base = if group.id.trim().is_empty() { format!("group-{first}") } else { group.id.trim().to_owned() };
            assigned.extend(ids.iter().cloned());
            groups.push(Group { id: fresh(base, &mut used), terminal_ids: ids, split_direction: group.split_direction });
        }
        for id in self.terminal_ids.iter().filter(|id| !assigned.contains(*id)) {
            groups.push(Group { id: fresh(format!("group-{id}"), &mut used), terminal_ids: vec![id.clone()], ..Default::default() });
        }
        self.groups = groups;
        if !self.terminal_ids.contains(&self.active) {
            self.active = self.terminal_ids.first().cloned().unwrap_or_default();
        }
        if !self.groups.iter().any(|group| group.id == self.active_group) {
            let group = self.groups.iter().find(|group| group.terminal_ids.contains(&self.active)).or(self.groups.first());
            self.active_group = group.map(|group| group.id.clone()).unwrap_or_default();
        }
        if !self.height.is_finite() || self.height <= 0. {
            self.height = HEIGHT;
        }
    }

    fn group_of(&self, terminal: &str) -> Option<usize> {
        self.groups.iter().position(|group| group.terminal_ids.iter().any(|id| id == terminal))
    }

    /// The group whose terminals are on screen.
    pub fn shown(&self) -> Option<&Group> {
        self.groups.iter().find(|group| group.id == self.active_group).or_else(|| self.groups.get(self.group_of(&self.active)?))
    }

    pub fn is_full(&self) -> bool {
        self.shown().is_some_and(|group| group.terminal_ids.len() >= MOST_PER_GROUP)
    }

    /// Takes a terminal out of its group and the empty group out of the list.
    fn detach(&mut self, terminal: &str) {
        if let Some(index) = self.group_of(terminal) {
            self.groups[index].terminal_ids.retain(|id| id != terminal);
            if self.groups[index].terminal_ids.is_empty() {
                self.groups.remove(index);
            }
        }
    }

    /// Shows a terminal in a group of its own.
    pub fn add(&mut self, terminal: &str) {
        if terminal.trim().is_empty() {
            return;
        }
        if !self.terminal_ids.iter().any(|id| id == terminal) {
            self.terminal_ids.push(terminal.into());
        }
        self.detach(terminal);
        let mut used = self.groups.iter().map(|group| group.id.clone()).collect();
        let id = fresh(format!("group-{terminal}"), &mut used);
        self.groups.push(Group { id: id.clone(), terminal_ids: vec![terminal.into()], ..Default::default() });
        (self.is_open, self.active, self.active_group) = (true, terminal.into(), id);
        self.normalize();
    }

    /// Shows a terminal beside the active one, unless its group is full.
    pub fn split(&mut self, terminal: &str, direction: Split) {
        if self.terminal_ids.is_empty() {
            return self.add(terminal);
        }
        if terminal.trim().is_empty() {
            return;
        }
        let is_new = !self.terminal_ids.iter().any(|id| id == terminal);
        if is_new && self.is_full() {
            return;
        }
        if is_new {
            self.terminal_ids.push(terminal.into());
        }
        self.detach(terminal);
        let shown = self.groups.iter().position(|group| group.id == self.active_group).or_else(|| self.group_of(&self.active));
        let index = shown.unwrap_or_else(|| {
            let mut used = self.groups.iter().map(|group| group.id.clone()).collect();
            self.groups.push(Group { id: fresh(format!("group-{}", self.active), &mut used), terminal_ids: vec![self.active.clone()], ..Default::default() });
            self.groups.len() - 1
        });
        let group = &mut self.groups[index];
        if !group.terminal_ids.iter().any(|id| id == terminal) {
            let at = group.terminal_ids.iter().position(|id| *id == self.active).map_or(group.terminal_ids.len(), |at| at + 1);
            group.terminal_ids.insert(at, terminal.into());
        }
        group.split_direction = direction;
        self.active_group = group.id.clone();
        (self.is_open, self.active) = (true, terminal.into());
        self.normalize();
    }

    pub fn set_open(&mut self, open: bool) {
        self.is_open = open;
    }

    pub fn set_height(&mut self, height: f32) {
        if height.is_finite() && height > 0. {
            self.height = height;
        }
    }

    pub fn activate(&mut self, terminal: &str) {
        if self.terminal_ids.iter().any(|id| id == terminal) {
            self.active = terminal.into();
            if let Some(index) = self.group_of(terminal) {
                self.active_group = self.groups[index].id.clone();
            }
        }
    }

    /// Forgets a terminal. Its neighbour becomes active, and closing the last one hides them all.
    pub fn close(&mut self, terminal: &str) {
        let Some(at) = self.terminal_ids.iter().position(|id| id == terminal) else { return };
        let mut remaining = self.terminal_ids.clone();
        remaining.remove(at);
        if remaining.is_empty() {
            *self = Self::default();
            return;
        }
        if self.active == terminal {
            let beside = self.group_of(terminal).map(|index| &self.groups[index].terminal_ids);
            let beside = beside.and_then(|ids| {
                let index = ids.iter().position(|id| id == terminal)?;
                ids.get(index + 1).or_else(|| ids.get(index.checked_sub(1)?)).cloned()
            });
            self.active = beside.unwrap_or_else(|| remaining[at.min(remaining.len() - 1)].clone());
        }
        self.terminal_ids = remaining;
        self.detach(terminal);
        let group = self.group_of(&self.active).unwrap_or(0);
        self.active_group = self.groups.get(group).map(|group| group.id.clone()).unwrap_or_default();
        self.normalize();
    }

    /// Follows the server's list: adds what it has, and closes what it had `before` and has no more.
    pub fn reconcile(&mut self, listed: &[String], before: &BTreeSet<String>) {
        self.normalize();
        self.terminal_ids.extend(listed.iter().cloned());
        self.normalize();
        let active = self.active.clone();
        let gone = |id: &String| !listed.contains(id);
        for id in before.iter().filter(|id| **id != active && gone(id)) {
            self.close(id);
        }
        if before.contains(&active) && gone(&active) {
            self.close(&active);
        }
    }

    /// The terminal before or after the active one, going round.
    pub fn beside(&self, forward: bool) -> Option<&str> {
        let rank = |group: &&Group| group.terminal_ids.iter().filter_map(|id| self.terminal_ids.iter().position(|other| other == id)).min();
        let mut groups: Vec<_> = self.groups.iter().collect();
        groups.sort_by_key(rank);
        let ids: Vec<&String> = groups.into_iter().flat_map(|group| &group.terminal_ids).collect();
        let at = ids.iter().position(|id| **id == self.active)?;
        Some(ids[(at + if forward { 1 } else { ids.len() - 1 }) % ids.len()])
    }
}

/// A thread's layout and what keeps it in step with the server's list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Thread {
    pub layout: Layout,
    /// What the server listed when this client last looked.
    observed: BTreeSet<String>,
    /// Tells one run of the server from the next, which starts with an empty list.
    manager: Option<String>,
    /// Closed here, though the server may still list them.
    #[serde(skip)]
    closed: BTreeSet<String>,
}

impl Thread {
    /// Runs `place`, which puts `terminal` somewhere.
    pub fn place(&mut self, terminal: &str, place: impl FnOnce(&mut Layout, &str)) {
        // An earlier listing was about an earlier terminal of this name.
        if !self.layout.terminal_ids.iter().any(|id| id == terminal) {
            self.observed.remove(terminal);
        }
        self.closed.remove(terminal);
        place(&mut self.layout, terminal);
    }

    /// A terminal starts anew under its old name, so news of the old one's end must not close it.
    pub fn restarted(&mut self, terminal: &str) {
        self.observed.remove(terminal);
    }

    /// Opens the terminals on this one, adding it if it is not there.
    pub fn show(&mut self, terminal: &str) {
        self.place(terminal, |layout, terminal| {
            if !layout.terminal_ids.iter().any(|id| id == terminal) {
                layout.add(terminal);
            }
            layout.activate(terminal);
            layout.set_open(true);
        });
    }

    pub fn set_open(&mut self, open: bool) {
        if open && self.layout.terminal_ids.is_empty() {
            self.place(FIRST, Layout::add);
        } else {
            self.layout.set_open(open);
        }
    }

    pub fn close(&mut self, terminal: &str) {
        self.closed.insert(terminal.into());
        self.layout.close(terminal);
    }

    /// Follows the server's list. `manager` names the server's run.
    pub fn list(&mut self, listed: &[String], manager: Option<&str>) {
        let open: Vec<_> = listed.iter().filter(|id| !self.closed.contains(*id)).cloned().collect();
        let before = if manager.is_some() && self.manager.as_deref() == manager { std::mem::take(&mut self.observed) } else { BTreeSet::new() };
        self.layout.reconcile(&open, &before);
        self.observed = listed.iter().cloned().collect();
        self.manager = manager.map(str::to_owned);
    }
}

fn number(terminal: &str) -> Option<&str> {
    let lower = terminal.get(..9).is_some_and(|start| start.eq_ignore_ascii_case("terminal-")).then_some(9);
    let rest = &terminal[lower.or_else(|| terminal.get(..5).filter(|start| start.eq_ignore_ascii_case("term-")).map(|_| 5))?..];
    let digits = rest.find(|character: char| !character.is_ascii_digit()).unwrap_or(rest.len());
    let is_unique = |suffix: &str| {
        let parts: Vec<_> = suffix.split('-').collect();
        parts.len() == 6 && parts[0].is_empty() && parts[1..].iter().zip([8, 4, 4, 4, 12]).all(|(part, len)| part.len() == len && part.bytes().all(|byte| byte.is_ascii_hexdigit()))
    };
    (digits > 0 && (digits == rest.len() || is_unique(&rest[digits..]))).then(|| &rest[..digits])
}

/// What a terminal is called when no program runs in it.
pub fn default_name(terminal: &str) -> String {
    number(terminal).map_or_else(|| terminal.into(), |number| format!("Terminal {number}"))
}

/// An id no listed terminal has. `suffix` makes it unique when the list may miss some.
pub fn next_id<'a>(taken: impl IntoIterator<Item = &'a str>, suffix: Option<&str>) -> String {
    let taken: HashSet<_> = taken.into_iter().filter_map(number).collect();
    let next = (1usize..).find(|index| !taken.contains(index.to_string().as_str())).unwrap_or(1);
    suffix.map_or_else(|| format!("term-{next}"), |suffix| format!("term-{next}-{suffix}"))
}
