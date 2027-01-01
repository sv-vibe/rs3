//! Sorts threads into sections and lays the sections out as rows.
use super::{
    Dot, Inbox, ListThread, Status, dot, is_snoozed,
    order::{ByCreation, active_keys, compare, sort_active, sort_pinned, sort_sent, sort_settled},
};
use rs3_wire::generated::ThreadGroup;
use serde::{Deserialize, Serialize};
use std::{collections::{HashMap, HashSet}, sync::Arc};

/// Threads a project's folder lists before "Show more".
const FOLDER_PREVIEW: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Pinned,
    Active,
    Working,
    Snoozed,
    Settled,
}

impl Section {
    pub const ALL: [Self; 5] = [Self::Pinned, Self::Active, Self::Working, Self::Snoozed, Self::Settled];

    /// Shelves have a header that opens and closes them.
    pub fn is_shelf(self) -> bool {
        self > Self::Active
    }

    fn name(self) -> &'static str {
        match self {
            Self::Pinned => "pinned",
            Self::Active => "active",
            Self::Working => "working",
            Self::Snoozed => "snoozed",
            Self::Settled => "settled",
        }
    }
}

/// Snoozed and Settled hold what was set aside, so their groups start closed.
pub fn starts_collapsed(section: Section) -> bool {
    matches!(section, Section::Snoozed | Section::Settled)
}

/// What to remember a group under that was toggled away from how its section starts. A group in
/// Pinned or Active shares one, so pinning it changes nothing.
pub fn toggle_key(section: Section, group: &str) -> String {
    if starts_collapsed(section) { format!("{}:{group}", section.name()) } else { group.to_owned() }
}

pub struct Folder {
    pub key: String,
    /// The `<environment>/<project>` of its projects.
    pub projects: Vec<String>,
    pub keep_empty: bool,
}

/// One folder for each project in place of the Active section.
pub struct Folders<'a> {
    pub folders: Vec<Folder>,
    pub closed: &'a HashSet<String>,
    pub show_all: &'a HashSet<String>,
}

pub struct Options<'a> {
    pub now: i64,
    /// With it, working threads have their own shelf.
    pub inbox: Option<&'a Inbox>,
    /// Only the projects with these `<environment>/<project>`.
    pub projects: Option<&'a HashSet<String>>,
    pub folders: Option<Folders<'a>>,
    pub open: Option<&'a str>,
    /// Copies that moved threads left here and that stay out of the list, as `left_behind` gives them.
    pub left_behind: &'a HashSet<Arc<str>>,
    pub toggled: &'a HashSet<String>,
    pub shelves: &'a HashSet<Section>,
    pub settled_limit: usize,
    /// Settled threads below this may be missing some between them.
    pub frontier: Option<(i64, Option<String>)>,
    /// Settled threads the server has and this does not.
    pub unloaded: usize,
    /// What a working thread shows while its environment is not connected.
    pub connection: &'a dyn Fn(&ListThread) -> Option<Status>,
}

#[derive(Clone, Debug)]
pub struct GroupHeading<'a> {
    pub group: ThreadGroup,
    pub section: Section,
    pub members: Vec<&'a ListThread>,
    /// The shelf shows only some of its threads.
    pub partial: bool,
    pub collapsed: bool,
    /// Holds the open thread.
    pub active: bool,
    pub dot: Option<Dot>,
    /// When all of them come back, if that is one time.
    pub wakes_at: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Shelf {
    pub section: Section,
    pub count: usize,
    pub open: bool,
}

#[derive(Clone, Debug)]
pub enum Entry<'a> {
    Thread { thread: &'a ListThread, section: Section, grouped: bool, ends_group: bool, in_folder: bool },
    Group(GroupHeading<'a>),
    Shelf(Shelf),
    Folder { key: String, closed: bool, dot: Option<Dot>, hidden: usize },
    FolderMore { key: String, hidden: usize },
    MoreSettled { hidden: usize },
}

pub struct Layout<'a> {
    pub entries: Vec<Entry<'a>>,
    pub sections: [Vec<&'a ListThread>; 5],
    /// Settled rows that may be listed, before the limit.
    pub listed_settled: usize,
    pub next_wake: Option<i64>,
}

/// The threads the list shows: none that are archived, under a listed parent, or continued elsewhere.
fn visible<'a>(threads: &[&'a ListThread], options: &Options) -> Vec<&'a ListThread> {
    let projects = options.projects;
    let by_key: HashMap<&str, &ListThread> = threads.iter().map(|thread| (&*thread.key, *thread)).collect();
    let has_listed_parent = |thread: &ListThread| thread.delegated_from.as_deref().and_then(|key| by_key.get(key)).is_some_and(|parent| !parent.archived);
    let in_scope = |thread: &ListThread| projects.is_none_or(|projects| projects.contains(&format!("{}/{}", thread.environment(), thread.project)));
    let mut listed: Vec<&ListThread> =
        threads.iter().copied().filter(|thread| !thread.archived && !thread.nested && !has_listed_parent(thread) && in_scope(thread) && !options.left_behind.contains(&thread.key)).collect();
    if listed.iter().any(|thread| thread.continues_as.is_some()) {
        let keys: HashSet<&str> = listed.iter().map(|thread| &*thread.key).collect();
        // While its node does not answer, only from here can the user take the thread back.
        listed.retain(|thread| thread.cut_off || thread.continues_as.as_deref().is_none_or(|key| !keys.contains(key)));
    }
    listed
}

/// The copies whose threads were archived or deleted where they went last, as `movedCopyKeysAtom`
/// in `threadShell.ts` finds them. `is_gone` answers for a thread that is in no list. Of a thread
/// given twice the later one counts, such as one the user has just archived here.
pub fn left_behind<'a>(threads: impl Iterator<Item = &'a ListThread>, is_gone: impl Fn(&str) -> bool) -> HashSet<Arc<str>> {
    let (mut held, mut copies): (HashMap<&str, &ListThread>, _) = (HashMap::new(), vec![]);
    for thread in threads {
        held.insert(&*thread.key, thread);
        copies.extend(thread.continues_as.as_deref().map(|next| (&thread.key, next)));
    }
    let ends_gone = |mut next: &'a str| {
        // No chain of moves is longer; only a loop would be.
        for _ in 0..copies.len() {
            match held.get(next) {
                Some(thread) if thread.archived => return true,
                Some(thread) => match thread.continues_as.as_deref() {
                    Some(further) => next = further,
                    None => return false,
                },
                None => return is_gone(next),
            }
        }
        false
    };
    copies.iter().filter(|(_, next)| ends_gone(next)).map(|(key, _)| (*key).clone()).collect()
}

fn groups<'a>(threads: &[&'a ListThread]) -> HashMap<&'a str, Vec<&'a ListThread>> {
    let mut groups: HashMap<&str, Vec<&ListThread>> = HashMap::new();
    for &thread in threads {
        if let Some(group) = thread.group_id() {
            groups.entry(group).or_default().push(thread);
        }
    }
    groups
}

/// Lists each group's threads together, at its first one's place or, with `first`, above the rest.
fn gather(threads: &mut Vec<&ListThread>, first: bool) {
    let mut groups = groups(threads);
    if groups.is_empty() {
        return;
    }
    let (mut top, mut rest) = (Vec::with_capacity(threads.len()), Vec::new());
    for thread in threads.drain(..) {
        match thread.group_id() {
            Some(group) => top.extend(groups.remove(group).unwrap_or_default()),
            None if first => rest.push(thread),
            None => top.push(thread),
        }
    }
    top.append(&mut rest);
    *threads = top;
}

/// The threads of each section, in order. Settled stays in settled order.
pub fn partition<'a>(threads: &[&'a ListThread], options: &Options) -> [Vec<&'a ListThread>; 5] {
    let visible = visible(threads, options);
    let inbox = options.inbox.filter(|_| options.folders.is_none());
    let mut sections: [Vec<&ListThread>; 5] = Default::default();
    for &thread in &visible {
        let section = match () {
            _ if is_snoozed(thread, options.now) => Section::Snoozed,
            _ if thread.settled => Section::Settled,
            _ if thread.is_pinned() => Section::Pinned,
            // A group stays in place while its threads work.
            _ if thread.group.is_none() && inbox.is_some_and(|inbox| inbox.is_working(thread)) => Section::Working,
            _ => Section::Active,
        };
        sections[section as usize].push(thread);
    }
    let [pinned, active, working, snoozed, settled] = &mut sections;
    // One pinned thread keeps its whole group in Pinned.
    let pinned_groups: HashSet<&str> = pinned.iter().filter_map(|thread| thread.group_id()).collect();
    if !pinned_groups.is_empty() {
        let joins = |thread: &&ListThread| thread.group_id().is_some_and(|group| pinned_groups.contains(group));
        let joined: Vec<_> = active.iter().copied().filter(joins).collect();
        active.retain(|thread| !joins(thread));
        pinned.extend(joined);
    }
    sort_pinned(pinned);
    gather(pinned, false);
    match inbox {
        _ if options.folders.is_some() => sort_sent(active),
        Some(inbox) => sort_active(active, &visible, inbox),
        None => sort_active(active, &visible, &ByCreation),
    }
    if options.folders.is_none() {
        gather(active, true);
    }
    sort_sent(working);
    snoozed.sort_by_key(|thread| thread.snoozed_until);
    sort_settled(settled);
    sections
}

/// The keys a drag plans with: of pins, and of active threads as they are listed now.
pub fn order_keys(threads: &[&ListThread], options: &Options) -> [HashMap<String, Option<String>>; 2] {
    let keys = |of: fn(&ListThread) -> &Option<String>| threads.iter().map(|thread| (thread.key.to_string(), of(thread).clone())).collect::<HashMap<_, _>>();
    let (pins, mut active) = (keys(|thread| &thread.pin_key), keys(|thread| &thread.active_key));
    let (visible, sections) = (visible(threads, options), partition(threads, options));
    let listed = match options.inbox {
        Some(inbox) => active_keys(&sections[Section::Active as usize], &visible, inbox),
        None => active_keys(&sections[Section::Active as usize], &visible, &ByCreation),
    };
    active.extend(listed.into_iter().map(|(id, key)| (id.to_owned(), Some(key))));
    [pins, active]
}

pub fn layout<'a>(threads: &[&'a ListThread], options: &Options) -> Layout<'a> {
    let mut sections = partition(threads, options);
    let next_wake = sections[Section::Snoozed as usize].first().and_then(|thread| thread.snoozed_until);
    gather(&mut sections[Section::Snoozed as usize], true);
    // Not every member has the group's icon; the first one that does decides.
    let groups = threads.iter().rev().filter(|thread| !thread.archived).filter_map(|thread| thread.group.as_ref());
    let icons = groups.filter(|group| group.icon.is_some()).map(|group| (group.id.as_str(), group)).collect();
    let mut rows = Rows { entries: Vec::new(), icons, options };
    rows.section(Section::Pinned, &sections[0], &sections[0]);
    match &options.folders {
        Some(folders) => rows.folders(folders, &sections[1]),
        None => rows.section(Section::Active, &sections[1], &sections[1]),
    }
    let is_open = |thread: &&ListThread| options.open == Some(&*thread.key);
    for section in [Section::Working, Section::Snoozed] {
        let held = &sections[section as usize];
        if held.is_empty() {
            continue;
        }
        let open = options.shelves.contains(&section);
        rows.entries.push(Entry::Shelf(Shelf { section, count: held.len(), open }));
        if open {
            rows.section(section, held, held);
        } else {
            rows.plain(section, held.iter().copied().filter(is_open), false);
        }
    }
    let settled = &sections[Section::Settled as usize];
    let is_listed = |thread: &&&ListThread| match (&options.frontier, thread.settled_at) {
        (Some((at, id)), Some(settled_at)) => settled_at > *at || settled_at == *at && id.as_deref().is_none_or(|id| thread.id() <= id),
        _ => true,
    };
    let listed: Vec<&ListThread> = settled.iter().filter(is_listed).copied().collect();
    let count = settled.len() + options.unloaded;
    if count > 0 {
        let open = options.shelves.contains(&Section::Settled);
        rows.entries.push(Entry::Shelf(Shelf { section: Section::Settled, count, open }));
        let mut page: Vec<&ListThread> = listed.iter().copied().take(options.settled_limit).collect();
        if !page.iter().any(|thread| is_open(thread)) {
            page.extend(settled.iter().copied().find(|thread| is_open(thread)));
        }
        gather(&mut page, false);
        if open {
            rows.section(Section::Settled, &page, settled);
            if count > page.len() {
                rows.entries.push(Entry::MoreSettled { hidden: count - page.len() });
            }
        } else {
            rows.plain(Section::Settled, page.into_iter().filter(is_open), false);
        }
    }
    Layout { entries: rows.entries, listed_settled: listed.len(), sections, next_wake }
}

struct Rows<'a, 'b> {
    entries: Vec<Entry<'a>>,
    icons: HashMap<&'a str, &'a ThreadGroup>,
    options: &'b Options<'b>,
}

impl<'a> Rows<'a, '_> {
    fn plain(&mut self, section: Section, threads: impl Iterator<Item = &'a ListThread>, in_folder: bool) {
        self.entries.extend(threads.map(|thread| Entry::Thread { thread, section, grouped: false, ends_group: false, in_folder }));
    }

    /// `loaded` is every thread of the shelf when `threads` is a page of it.
    fn section(&mut self, section: Section, threads: &[&'a ListThread], loaded: &[&'a ListThread]) {
        let mut groups = groups(threads);
        let all = if groups.is_empty() || threads.len() == loaded.len() { HashMap::new() } else { self::groups(loaded) };
        for &thread in threads {
            let Some(id) = thread.group_id() else {
                self.plain(section, std::iter::once(thread), false);
                continue;
            };
            let Some(members) = groups.remove(id) else { continue };
            let open = members.iter().position(|member| self.options.open == Some(&*member.key));
            let collapsed = self.options.toggled.contains(&toggle_key(section, id)) != starts_collapsed(section);
            let wake = members[0].snoozed_until;
            let shown = match open {
                _ if !collapsed => 0..members.len(),
                Some(at) => at..at + 1,
                None => 0..0,
            };
            let mut group = thread.group.clone().unwrap_or_else(|| unreachable!());
            if let Some(with_icon) = self.icons.get(id) {
                group.icon.clone_from(&with_icon.icon);
            }
            let last = shown.end;
            let rows = members[shown.clone()].iter().zip(shown).map(|(thread, at)| Entry::Thread { thread, section, grouped: true, ends_group: at + 1 == last, in_folder: false });
            let rows: Vec<_> = rows.collect();
            self.entries.push(Entry::Group(GroupHeading {
                group,
                section,
                partial: all.get(id).is_some_and(|all| all.len() > members.len()),
                collapsed,
                active: open.is_some(),
                dot: if collapsed { dot(members.iter().copied(), self.options.connection) } else { None },
                wakes_at: wake.filter(|_| section == Section::Snoozed && members.iter().all(|member| member.snoozed_until == wake)),
                members,
            }));
            self.entries.extend(rows);
        }
    }

    fn folders(&mut self, folders: &Folders, threads: &[&'a ListThread]) {
        for (folder, threads) in folder_threads(&folders.folders, threads) {
            let closed = folders.closed.contains(&folder.key);
            let shows_all = !closed && folders.show_all.contains(&folder.key);
            let preview = if closed { 0 } else { FOLDER_PREVIEW };
            let is_kept = |at: usize, thread: &ListThread| at < preview || self.options.open == Some(&*thread.key);
            let surplus: Vec<&ListThread> = threads.iter().enumerate().filter(|(at, thread)| !is_kept(*at, thread)).map(|(_, thread)| *thread).collect();
            let hidden: &[&ListThread] = if shows_all { &[] } else { &surplus };
            let shown: Vec<&ListThread> = threads.iter().enumerate().filter(|(at, thread)| shows_all || is_kept(*at, thread)).map(|(_, thread)| *thread).collect();
            self.entries.push(Entry::Folder { key: folder.key.clone(), closed, hidden: hidden.len(), dot: dot(hidden.iter().copied(), self.options.connection) });
            self.plain(Section::Active, shown.into_iter(), true);
            if !closed && !surplus.is_empty() {
                self.entries.push(Entry::FolderMore { key: folder.key.clone(), hidden: hidden.len() });
            }
        }
    }
}

/// Stale filters, including projects since archived, fall back to all projects.
pub fn project_folders(groups: &[super::ProjectGroup], selected: &std::collections::BTreeSet<String>) -> Vec<Folder> {
    let scoped = |group: &super::ProjectGroup| !group.archived && selected.contains(&group.key);
    let filtered = groups.iter().any(scoped);
    let open = groups.iter().filter(|group| !group.archived && (!filtered || scoped(group)));
    let archived = groups.iter().filter(|group| !filtered && group.archived);
    open.chain(archived).map(|group| Folder {
        key: group.key.clone(), projects: group.projects.clone(), keep_empty: filtered || group.pinned && !group.archived,
    }).collect()
}

pub fn folder_threads<'a, 'b>(folders: &'b [Folder], threads: &[&'a ListThread]) -> impl Iterator<Item = (&'b Folder, Vec<&'a ListThread>)> {
    let place: HashMap<&str, usize> = folders.iter().enumerate().flat_map(|(at, folder)| folder.projects.iter().map(move |project| (project.as_str(), at))).collect();
    let mut held = vec![vec![]; folders.len()];
    for &thread in threads {
        if let Some(&at) = place.get(format!("{}/{}", thread.environment(), thread.project).as_str()) {
            held[at].push(thread);
        }
    }
    folders.iter().zip(held).filter(|(folder, threads)| folder.keep_empty || !threads.is_empty())
}

/// The groups a thread can join, by name: those with a thread that is not settled.
pub fn joinable_groups(threads: &[&ListThread]) -> Vec<ThreadGroup> {
    let listed: Vec<&ListThread> = threads.iter().copied().filter(|thread| !thread.archived && !thread.nested).collect();
    let open = groups(&listed).into_values().filter(|members| members.iter().any(|thread| !thread.settled));
    let with_icon = |members: Vec<&ListThread>| {
        let mut groups = members.iter().filter_map(|thread| thread.group.as_ref());
        groups.clone().find(|group| group.icon.is_some()).or_else(|| groups.next()).cloned()
    };
    let mut found: Vec<ThreadGroup> = open.filter_map(with_icon).collect();
    found.sort_by(|a, b| compare(&a.name, &b.name).then_with(|| a.id.cmp(&b.id)));
    found
}

/// What pinning a group's heading acts on. Unpinning reaches the pinned members out of sight too,
/// since any of them would bring the group back.
pub fn pin_targets<'a>(heading: &GroupHeading<'a>, threads: &[&'a ListThread]) -> Vec<&'a ListThread> {
    if heading.section != Section::Pinned {
        return heading.members.clone();
    }
    threads.iter().copied().filter(|thread| !thread.archived && thread.is_pinned() && thread.group_id() == Some(&heading.group.id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rs3_wire::generated::OrchestrationV2ThreadShell as Shell;
    use serde_json::json;

    fn thread(key: &str, moved_to: Option<&str>) -> ListThread {
        let (environment, id) = key.split_once('/').unwrap();
        let at = "2026-12-24T11:00:00.000Z";
        let mut shell = json!({
            "activeProviderThreadId": null, "activeRunId": null, "archivedAt": null, "branch": null, "createdAt": at, "createdBy": "user",
            "creationSource": "web", "deletedAt": null, "forkedFrom": null, "hasActionableProposedPlan": false, "id": id, "interactionMode": "default",
            "itemCount": 0, "latestRunId": null, "latestUserMessageAt": null, "latestVisibleMessage": null,
            "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": id }, "modelSelection": { "instanceId": "opencode", "model": "m" },
            "pendingRuntimeRequest": null, "projectId": "p", "providerInstanceId": "opencode", "runtimeMode": "full-access", "settledAt": null,
            "settledOverride": null, "status": "idle", "title": id, "updatedAt": at, "visibleItemCount": 0, "worktreePath": null,
        });
        if let Some((environment, id)) = moved_to.and_then(|key| key.split_once('/')) {
            shell["handoff"] = json!({ "state": "departed", "handoffId": "h", "environmentId": environment, "threadId": id, "label": "There" });
        }
        ListThread::new(environment, &serde_json::from_value::<Shell>(shell).unwrap(), None)
    }

    #[test]
    fn all_copies_follow_a_thread_that_is_gone_from_its_last_node() {
        let copies = [thread("a/1", Some("b/2")), thread("b/2", Some("c/3")), thread("a/4", Some("c/5")), thread("a/6", Some("b/7")), thread("b/7", Some("a/6"))];
        let mut found: Vec<_> = left_behind(copies.iter(), |key| key == "c/3").iter().map(ToString::to_string).collect();
        found.sort();
        assert_eq!(found, ["a/1", "b/2"]);
        let last = thread("c/3", None);
        assert!(left_behind(copies.iter().chain([&last]), |_| false).is_empty());
        let archived = ListThread { archived: true, ..last.clone() };
        assert_eq!(left_behind(copies.iter().chain([&last, &archived]), |_| false).len(), 2);
    }
}
