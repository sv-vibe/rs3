//! Where a dragged row lands and what to write for it. A port of `resolveSidebarDropTarget`,
//! `planSidebarThreadDrop` and `planSidebarGroupMove` in the web app's `Sidebar.logic.ts`.
use super::{
    Section, active_order_key_at,
    order::{key_between, reorder},
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    PinnedHeader,
    /// Stands for an empty Active section.
    ActivePlaceholder,
    /// Stands for an empty Settled section while a thread is dragged.
    SettledPlaceholder,
    /// Between Pinned and Active.
    PinnedDivider,
    WorkingHeader,
    SnoozedHeader,
    SettledHeader,
}

/// The list as a drag sees it. A closed group still lists its threads, as hidden ones.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Thread { key: String, section: Section, group: Option<String>, hidden: bool },
    Group { key: String, section: Section, group: String, collapsed: bool },
    Marker(Marker),
}

impl Item {
    fn key(&self) -> &str {
        match self {
            Self::Thread { key, .. } | Self::Group { key, .. } => key,
            Self::Marker(_) => "",
        }
    }

    fn group(&self) -> Option<&str> {
        match self {
            Self::Thread { group, .. } => group.as_deref(),
            Self::Group { group, .. } => Some(group),
            Self::Marker(_) => None,
        }
    }

    fn is_loose(&self) -> bool {
        matches!(self, Self::Thread { group: None, .. })
    }
}

fn in_group(item: Option<&Item>, id: &str) -> bool {
    matches!(item, Some(Item::Thread { group: Some(group), .. }) if group == id)
}

fn section_at(items: &[Item], at: usize) -> Section {
    let after = |section, item: &Item| match item {
        Item::Marker(Marker::PinnedDivider) => Section::Active,
        Item::Marker(Marker::WorkingHeader) => Section::Working,
        Item::Marker(Marker::SnoozedHeader) => Section::Snoozed,
        Item::Marker(Marker::SettledHeader) => Section::Settled,
        _ => section,
    };
    items.iter().take(at).fold(Section::Pinned, after)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// Pinned, Active or Settled.
    pub section: Section,
    pub pinned_order: Vec<String>,
    pub active_order: Vec<String>,
    /// The group the dropped thread ends in.
    pub group: Option<String>,
    /// The threads between whose keys the rows land, when the section has a group in it: a group is
    /// where its first thread is, so the neighbours on screen do not say.
    pub bounds: Option<(Option<String>, Option<String>)>,
    /// The thread that becomes the first of the group this one leaves.
    pub heir: Option<String>,
    /// The threads above it in the group it ends in.
    pub above: Vec<String>,
    /// It lands where it was.
    pub stays: bool,
}

/// Where dropping `items[active]` on `items[over]` puts it. A thread joins the group it lands
/// between or under the heading of, and otherwise leaves its own. A heading takes its threads along.
pub fn target(items: &[Item], active_at: usize, over_at: usize) -> Option<Target> {
    let (active, over) = (items.get(active_at)?, items.get(over_at)?);
    let heading = match active {
        Item::Marker(_) => return None,
        Item::Group { group, .. } => Some(group.as_str()),
        Item::Thread { .. } => None,
    };
    let mut end = active_at + 1;
    while heading.is_some_and(|group| in_group(items.get(end), group)) {
        end += 1;
    }
    let block = &items[active_at..end];
    let rest = [&items[..active_at], &items[end..]].concat();
    let down = over_at > active_at;
    let mut at = if down { active_at.max((over_at + 1).saturating_sub(block.len())) } else { over_at };
    if heading.is_some() {
        let host = at.checked_sub(1).and_then(|at| rest[at].group()).filter(|host| in_group(rest.get(at), host)).map(str::to_owned);
        if let Some(host) = host {
            if down {
                while in_group(rest.get(at), &host) {
                    at += 1;
                }
            } else {
                while at > 0 && in_group(rest.get(at - 1), &host) {
                    at -= 1;
                }
                at -= 1;
            }
        }
    } else if let Item::Group { group, collapsed, .. } = over
        && !down
    {
        if *collapsed || !in_group(items.get(over_at + 1), group) {
            at += 1;
        }
    } else if down && let Item::Thread { group: Some(id), .. } = over {
        while matches!(rest.get(at), Some(Item::Thread { group: Some(group), hidden: true, .. }) if group == id) {
            at += 1;
        }
    }
    let moved = [&rest[..at], block, &rest[at..]].concat();
    let section = section_at(&moved, at);
    if matches!(section, Section::Working | Section::Snoozed) {
        return None;
    }
    if let Item::Group { section: from, .. } = active
        && (section != *from || section == Section::Settled)
    {
        return None;
    }
    let (mut pinned_order, mut active_order) = (vec![], vec![]);
    let mut lists_group = active.group().is_some();
    let mut current = Section::Pinned;
    for item in &moved {
        match item {
            Item::Marker(Marker::PinnedDivider) => current = Section::Active,
            Item::Marker(Marker::WorkingHeader | Marker::SnoozedHeader | Marker::SettledHeader) => break,
            Item::Marker(_) => {}
            Item::Thread { key, .. } => if current == Section::Pinned { &mut pinned_order } else { &mut active_order }.push(key.clone()),
            Item::Group { .. } => lists_group |= current == section,
        }
    }
    let before = at.checked_sub(1).and_then(|at| moved.get(at));
    let after = moved.get(at + block.len());
    let own = active.group();
    let group = if heading.is_some() || section == Section::Settled || over_at == active_at {
        own
    } else {
        match before {
            Some(Item::Group { group, .. }) => Some(group.as_str()),
            Some(Item::Thread { group: Some(group), .. }) if in_group(after, group) || Some(group.as_str()) == own => Some(group.as_str()),
            _ => None,
        }
    };
    let below = moved[at + block.len()..].iter().enumerate().find(|(index, item)| match item {
        Item::Marker(marker) => !matches!(marker, Marker::ActivePlaceholder | Marker::SettledPlaceholder),
        Item::Thread { .. } => true,
        Item::Group { group, .. } => in_group(moved.get(at + block.len() + index + 1), group),
    });
    // Active lists groups above other threads, so nothing crosses that line.
    let crosses = match group {
        None => below.is_some_and(|(_, item)| item.group().is_some()),
        Some(_) => before.is_some_and(Item::is_loose),
    };
    if section == Section::Active && crosses {
        return None;
    }
    let lead = |from: Option<usize>, step: isize| {
        let mut index = from?;
        loop {
            let item = moved.get(index)?;
            let next = index.checked_add_signed(step);
            match item {
                Item::Marker(Marker::PinnedHeader | Marker::ActivePlaceholder | Marker::SettledPlaceholder) => index = next?,
                Item::Marker(_) => return None,
                // Within Active, only units of the same kind bound each other.
                item if section == Section::Active && item.is_loose() == group.is_some() => index = next?,
                Item::Thread { key, group: None, .. } => return Some(key.clone()),
                item => {
                    let id = item.group()?;
                    let mut first = index;
                    while first > 0 && in_group(moved.get(first - 1), id) {
                        first -= 1;
                    }
                    if matches!(item, Item::Group { .. }) {
                        first += 1;
                    }
                    // A heading whose only thread is being dragged has nothing to be placed by.
                    if in_group(moved.get(first), id) {
                        return Some(moved[first].key().to_owned());
                    }
                    index = next?;
                }
            }
        }
    };
    let joins = heading.is_none() && group.is_some();
    let next = items.get(active_at + 1);
    let leads_group = heading.is_none() && own.is_some_and(|own| in_group(next, own)) && active_at > 0 && matches!(items[active_at - 1], Item::Group { .. });
    let keeps_lead = group == own && matches!(before, Some(Item::Group { .. }));
    let mut top = at;
    while joins && top > 0 && group.is_some_and(|group| in_group(moved.get(top - 1), group)) {
        top -= 1;
    }
    let bounds = (lists_group && section != Section::Settled).then(|| {
        let first = match before {
            Some(Item::Thread { key, .. }) if joins => Some(key.clone()),
            _ => lead(at.checked_sub(if joins { 2 } else { 1 }), -1),
        };
        let last = match (joins, group) {
            (true, Some(group)) => after.filter(|_| in_group(after, group)).map(|item| item.key().to_owned()),
            _ => lead(Some(at + block.len()), 1),
        };
        (first, last)
    });
    Some(Target {
        section,
        pinned_order,
        active_order,
        group: group.map(str::to_owned),
        bounds,
        heir: next.filter(|_| leads_group && !keeps_lead).map(|item| item.key().to_owned()),
        above: if joins { moved[top..at].iter().map(|item| item.key().to_owned()).collect() } else { vec![] },
        stays: at == active_at && group == own,
    })
}

/// A new key for a thread.
pub type Write = (String, String);
type Keys = HashMap<String, Option<String>>;

fn keys_within(bounds: (Option<&str>, Option<&str>), keys: &Keys, count: usize, top: Option<&str>) -> Option<Vec<String>> {
    let key_of = |id: Option<&str>| match id {
        None => Some(None),
        Some(id) => keys.get(id)?.as_deref().map(Some),
    };
    let (before, after) = (key_of(bounds.0)?, key_of(bounds.1)?);
    let taken: HashSet<&str> = keys.values().filter_map(|key| key.as_deref()).collect();
    let mut lower = match (before, top) {
        // Leaves room above the first active row for threads that come back.
        (None, Some(top)) if after.is_none_or(|after| top < after) => Some(top.to_owned()),
        _ => before.map(str::to_owned),
    };
    let mut found = Vec::with_capacity(count);
    while found.len() < count {
        let mut key = key_between(lower.as_deref(), after)?;
        while taken.contains(key.as_str()) {
            key = key_between(Some(&key), after)?;
        }
        found.push(key.clone());
        lower = Some(key);
    }
    Some(found)
}

fn top_of(section: Section, now: i64) -> Option<String> {
    (section == Section::Active).then(|| active_order_key_at(now))
}

/// The keys that move a group with these `members`, in order.
pub fn plan_group_move(members: &[String], target: &Target, keys: &Keys, writable: &HashSet<String>, now: i64) -> Option<Vec<Write>> {
    let (before, after) = target.bounds.as_ref()?;
    if members.iter().any(|key| !writable.contains(key)) {
        return None;
    }
    let found = keys_within((before.as_deref(), after.as_deref()), keys, members.len(), top_of(target.section, now).as_deref())?;
    Some(members.iter().cloned().zip(found).collect())
}

/// A dropped thread as it was.
pub struct Drop<'a> {
    pub key: &'a str,
    pub section: Section,
    pub pinned: bool,
    pub settled: bool,
    pub pinned_order: &'a [String],
    pub active_order: &'a [String],
    pub pin_keys: &'a Keys,
    pub active_keys: &'a Keys,
    pub writable: &'a HashSet<String>,
    pub now: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    Reorder(Vec<Write>),
    Pin { key: Option<String>, others: Vec<Write> },
    Activate { writes: Vec<Write>, unpin: bool, unsettle: bool, wake: bool },
    Settle,
}

pub fn plan_drop(dropped: &Drop, target: &Target) -> Option<Plan> {
    if dropped.section == Section::Working || target.stays {
        return None;
    }
    let unmoved = |order: &[String], held: &[String]| dropped.section == target.section && target.heir.is_none() && order == held;
    match target.section {
        Section::Settled => (dropped.section != Section::Settled).then_some(Plan::Settle),
        Section::Pinned => {
            if unmoved(&target.pinned_order, dropped.pinned_order) {
                return None;
            }
            let writes = arrange(dropped, target, &target.pinned_order, dropped.pin_keys)?;
            if dropped.section == Section::Pinned {
                return (!writes.is_empty()).then_some(Plan::Reorder(writes));
            }
            let key = writes.iter().find(|(id, _)| id == dropped.key).map(|(_, key)| key.clone());
            let others = writes.into_iter().filter(|(id, _)| dropped.pinned || id != dropped.key).collect();
            Some(Plan::Pin { key, others })
        }
        _ => {
            if unmoved(&target.active_order, dropped.active_order) {
                return None;
            }
            let writes = arrange(dropped, target, &target.active_order, dropped.active_keys)?;
            Some(Plan::Activate { writes, unpin: dropped.pinned, unsettle: dropped.settled, wake: dropped.section == Section::Snoozed })
        }
    }
}

fn arrange(dropped: &Drop, target: &Target, order: &[String], keys: &Keys) -> Option<Vec<Write>> {
    let (moved, writable) = (dropped.key, dropped.writable);
    if !writable.contains(moved) {
        return None;
    }
    let key_of = |id: &str| keys.get(id).and_then(|key| key.as_deref());
    let top = top_of(target.section, dropped.now);
    let Some((before, after)) = &target.bounds else {
        let ids: Vec<&str> = order.iter().map(String::as_str).filter(|id| writable.contains(*id) || key_of(id).is_some()).collect();
        let writes = reorder(&ids, keys, moved, &|id| writable.contains(id), top.as_deref());
        if writes.iter().any(|(id, _)| !writable.contains(id)) {
            return None;
        }
        // Threads without a key sort first in Active and last in Pinned. One this client cannot
        // write to would end up on the wrong side of the rows that get keys.
        let (mut frozen_before, mut written_before) = (false, false);
        for id in order {
            let frozen = !writable.contains(id) && key_of(id).is_none();
            let written = writes.iter().any(|(written, _)| written == id);
            if target.section == Section::Active && frozen && written_before || target.section == Section::Pinned && written && frozen_before {
                return None;
            }
            frozen_before |= frozen;
            written_before |= written;
        }
        return Some(writes);
    };
    // The next thread takes the key of the first one that leaves, so the group stays where it is.
    let own = key_of(moved).filter(|_| dropped.section == target.section);
    let heir = target.heir.as_deref().filter(|heir| target.section == Section::Pinned || key_of(heir).is_some());
    let mut heir_write = None;
    if let (Some(own), Some(heir)) = (own, heir) {
        if !writable.contains(heir) {
            return None;
        }
        let mut key = own.to_owned();
        if target.section == Section::Pinned {
            // Equal keys sort by id, and the heir has another id than the thread it stands in for.
            let tied = |id: &String| id != moved && id != heir && key_of(id) == Some(own);
            let at = order.iter().position(|id| id == heir).unwrap_or(order.len());
            let above = order[..at].iter().any(tied);
            let below = order.get(at + 1..).unwrap_or_default().iter().any(tied);
            let all = || keys.values().filter_map(|key| key.as_deref());
            key = match (above, below) {
                (false, false) => key,
                (true, true) => return None,
                (true, false) => key_between(Some(own), all().filter(|key| *key > own).min())?,
                (false, true) => key_between(all().filter(|key| *key < own).max(), Some(own))?,
            };
        }
        heir_write = Some((heir.to_owned(), key));
    }
    let mut placed = keys.clone();
    placed.extend(heir_write.clone().map(|(id, key)| (id, Some(key))));
    let has_key = |id: &str| placed.get(id).is_some_and(Option::is_some);
    // A pinned group lists threads without a key last, so those above the drop need one as well.
    let above: &[String] = if target.section == Section::Pinned && target.group.is_some() { &target.above } else { &[] };
    let from = above.iter().position(|id| !has_key(id));
    let run: Vec<&str> = above[from.unwrap_or(above.len())..].iter().map(String::as_str).chain([moved]).collect();
    let is_pinned_group = target.section == Section::Pinned && target.group.is_some();
    let is_open = from.is_some_and(|from| from > 0) || is_pinned_group && after.as_deref().is_some_and(|after| !has_key(after));
    let found = if from == Some(0) || run.iter().any(|id| !writable.contains(*id)) {
        None
    } else {
        let before = from.map_or(before.as_deref(), |from| Some(above[from - 1].as_str()));
        keys_within((before, after.as_deref().filter(|_| !is_open)), &placed, run.len(), top.as_deref())
    };
    let Some(found) = found else {
        // Without a key to write, a thread that changes section takes its usual place there.
        return (dropped.section != target.section).then(Vec::new);
    };
    let mut writes: Vec<Write> = run.into_iter().map(str::to_owned).zip(found).collect();
    let last = writes.pop();
    Some(last.into_iter().chain(heir_write).chain(writes).collect())
}
