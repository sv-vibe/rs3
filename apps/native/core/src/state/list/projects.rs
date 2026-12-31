//! Which projects are one: clones of a repository, or one folder, on several machines. A port of `projectGrouping.ts`.
use super::{ListThread, compare, millis};
use rs3_wire::generated::{OrchestrationProjectShell as Shell, RepositoryIdentity, StoredProjectIcon};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Grouping {
    #[default]
    Repository,
    /// A project in a folder of a repository stays apart from the others of it.
    RepositoryPath,
    Separate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectOrder {
    #[default]
    UpdatedAt,
    CreatedAt,
    Manual,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    /// `<environment>/<project>`.
    pub key: String,
    pub title: String,
    pub renamed: bool,
    pub root: String,
    /// `root` on its machine, whatever project it is.
    place: String,
    identity: Option<RepositoryIdentity>,
    /// The same on every node of a group that has this folder.
    shared: Option<String>,
    /// The folder for threads that belong to no project.
    pub is_scratch: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub pinned: bool,
    pub archived: bool,
    pub icon: Option<StoredProjectIcon>,
    pub icon_path: Option<String>,
}

fn is_windows(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with("\\\\") || bytes.len() > 1 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes.get(2).is_none_or(|byte| matches!(byte, b'/' | b'\\'))
}

/// A path without what makes two spellings of the same one differ.
fn same_path(path: &str) -> String {
    let path = path.trim();
    if is_windows(path) {
        let plain = path.replace('/', "\\").to_lowercase();
        let short = plain.trim_end_matches('\\');
        return if short.len() == 2 && plain.len() > 2 { format!("{short}\\") } else { short.to_owned() };
    }
    let short = path.trim_end_matches('/');
    if short.is_empty() && !path.is_empty() { "/".into() } else { short.to_owned() }
}

impl Project {
    pub fn new(environment: &str, shell: &Shell, scratch_root: Option<&str>) -> Self {
        let place = same_path(&shell.workspace_root);
        let time = |at: &Option<Option<String>>| at.as_ref().is_some_and(Option::is_some);
        Self {
            key: format!("{environment}/{}", shell.id),
            title: shell.title.clone(),
            renamed: shell.has_custom_title == Some(true),
            is_scratch: scratch_root.is_some_and(|root| same_path(root) == place),
            place: format!("{environment}:{place}"),
            root: shell.workspace_root.clone(),
            identity: shell.repository_identity.clone().flatten(),
            shared: shell.shared_id.clone().flatten(),
            created_at: millis(&shell.created_at),
            updated_at: millis(&shell.updated_at),
            pinned: time(&shell.pinned_at),
            archived: time(&shell.archived_at),
            icon: shell.project_icon.clone().flatten(),
            icon_path: shell.favicon_path.clone().flatten(),
        }
    }

    pub fn environment(&self) -> &str {
        self.key.split_once('/').map_or("", |(environment, _)| environment)
    }

    fn path(&self) -> &str {
        &self.place[self.environment().len() + 1..]
    }
}

fn repository(identity: &RepositoryIdentity) -> &str {
    identity.origin.as_ref().map_or(&identity.canonical_key, |origin| &origin.canonical_key)
}

fn repository_name(identity: &RepositoryIdentity) -> Option<&str> {
    match &identity.origin {
        Some(origin) => Some(origin.display_name.as_ref().unwrap_or(&origin.canonical_key)),
        None => identity.display_name.as_deref(),
    }
}

/// Where in its repository a project is: empty for the whole of it.
fn folder(project: &Project, identity: &RepositoryIdentity) -> Option<String> {
    let root = identity.root_path.as_deref().map(str::trim).filter(|root| !root.is_empty())?;
    // Git for Windows writes network paths with slashes.
    let is_share = project.path().starts_with("\\\\") && root.strip_prefix("//").is_some_and(|rest| rest.split(['/', '\\']).take(2).filter(|part| !part.is_empty()).count() == 2);
    let root = same_path(&if is_share { root.replace('/', "\\") } else { root.to_owned() });
    if project.path() == root {
        return Some(String::new());
    }
    let separator = if is_windows(&root) || !root.starts_with('/') && root.contains('\\') { '\\' } else { '/' };
    let inner = project.path().strip_prefix(root.trim_end_matches(separator))?.strip_prefix(separator)?;
    Some(inner.replace('\\', if separator == '\\' { "/" } else { "\\" }))
}

/// Projects shown as one.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectGroup {
    pub key: String,
    pub label: String,
    /// Indices of its projects, one for each place; the first stands for the others.
    pub members: Vec<usize>,
    /// The key of every project in it.
    pub projects: Vec<String>,
    pub pinned: bool,
    pub archived: bool,
}

pub fn group_projects(projects: &[Project], grouping: Grouping) -> Vec<ProjectGroup> {
    let mut places: Vec<Vec<usize>> = Vec::new();
    let mut found: HashMap<&str, usize> = HashMap::new();
    for (index, project) in projects.iter().enumerate() {
        let at = *found.entry(&project.place).or_insert(places.len());
        if at == places.len() {
            places.push(vec![]);
        }
        places[at].push(index);
    }
    let fresher = |a: &usize, b: &usize| (projects[*a].updated_at, &projects[*a].key).cmp(&(projects[*b].updated_at, &projects[*b].key));
    let mut groups: Vec<(ProjectGroup, Vec<Option<&RepositoryIdentity>>)> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    for place in places {
        let Some(winner) = place.iter().copied().max_by(fresher) else { continue };
        let project = &projects[winner];
        // A project added again has no identity until the server has looked.
        let identified = place.iter().copied().filter(|&at| projects[at].identity.is_some()).max_by(fresher);
        let source = if project.identity.is_some() { winner } else { identified.unwrap_or(winner) };
        let identity = projects[source].identity.as_ref();
        let key = match identity {
            _ if project.is_scratch => "\0no-project".to_owned(),
            Some(identity) if grouping != Grouping::Separate && !repository(identity).is_empty() => {
                let folder = folder(&projects[source], identity).filter(|folder| grouping == Grouping::RepositoryPath && !folder.is_empty());
                folder.map_or_else(|| repository(identity).to_owned(), |folder| format!("{}::{folder}", repository(identity)))
            }
            _ => project.shared.as_ref().filter(|_| grouping != Grouping::Separate).map_or_else(|| project.place.clone(), |id| format!("shared:{id}")),
        };
        let at = *by_key.entry(key.clone()).or_insert(groups.len());
        if at == groups.len() {
            groups.push((ProjectGroup { key, label: String::new(), members: vec![], projects: vec![], pinned: false, archived: true }, vec![]));
        }
        let (group, identities) = &mut groups[at];
        group.members.push(winner);
        group.projects.extend(place.iter().map(|&at| projects[at].key.clone()));
        group.pinned |= project.pinned;
        group.archived &= project.archived;
        identities.push(identity);
    }
    let finish = |(mut group, identities): (ProjectGroup, Vec<Option<&RepositoryIdentity>>)| {
        let members: Vec<(&Project, Option<&RepositoryIdentity>)> = group.members.iter().map(|&at| &projects[at]).zip(identities).collect();
        let open = |at: &usize| group.archived || !members[*at].0.archived;
        let is_root = |at: &usize| members[*at].0.identity.as_ref().is_some_and(|identity| folder(members[*at].0, identity).as_deref() == Some(""));
        let candidates: Vec<usize> = (0..members.len()).filter(open).collect();
        let lead = candidates.iter().copied().find(is_root).or(candidates.first().copied()).unwrap_or(0);
        group.label = if group.key.starts_with('\0') {
            "No project".into()
        } else if members.len() == 1 {
            members[0].0.title.clone()
        } else {
            label(&group.key, lead, &members)
        };
        group.members[..=lead].rotate_right(1);
        group
    };
    groups.into_iter().map(finish).collect()
}

fn unique<'a>(values: impl Iterator<Item = Option<&'a str>>) -> Vec<&'a str> {
    let mut seen = HashSet::new();
    values.flatten().map(str::trim).filter(|value| !value.is_empty() && seen.insert(*value)).collect()
}

/// The name of several projects: the one they were given, then the repository's.
fn label(key: &str, lead: usize, members: &[(&Project, Option<&RepositoryIdentity>)]) -> String {
    let is_subfolder = |(project, identity): &(&Project, Option<&RepositoryIdentity>)| {
        identity.is_some_and(|identity| key == repository(identity) && folder(project, identity).is_some_and(|folder| !folder.is_empty()))
    };
    let given = unique(members.iter().filter(|member| member.0.renamed && !is_subfolder(member)).map(|member| Some(member.0.title.as_str())));
    if let [only] = given[..] {
        return only.to_owned();
    }
    let lead = members[lead].0;
    if members.iter().any(|(_, identity)| identity.is_some_and(|identity| key.strip_prefix(repository(identity)).is_some_and(|rest| rest.starts_with("::")))) {
        return lead.title.clone();
    }
    let titles = unique(members.iter().map(|member| Some(member.0.title.as_str())));
    let shown = unique(members.iter().map(|member| member.1.and_then(repository_name)));
    let names = unique(members.iter().map(|member| member.1.and_then(|identity| identity.name.as_deref())));
    if let [only] = titles[..]
        && (members.iter().any(|member| member.0.renamed) || !shown.contains(&only) && !names.contains(&only))
    {
        return only.to_owned();
    }
    if let [only] = shown[..] {
        return only.to_owned();
    }
    if let [only] = names[..] {
        return only.to_owned();
    }
    let of_lead = lead.identity.as_ref().filter(|identity| key == repository(identity));
    of_lead.and_then(|identity| repository_name(identity).or(identity.name.as_deref())).unwrap_or(&lead.title).to_owned()
}

/// Puts the groups in the chosen order, pinned ones first. `manual` holds keys in the user's order.
pub fn sort_projects(groups: &mut [ProjectGroup], projects: &[Project], threads: &[&ListThread], order: ProjectOrder, manual: &[String]) {
    if order == ProjectOrder::Manual {
        let place: HashMap<&str, usize> = manual.iter().enumerate().map(|(at, key)| (key.as_str(), at)).collect();
        groups.sort_by_key(|group| (!group.pinned, place.get(group.key.as_str()).copied().unwrap_or(usize::MAX)));
        return;
    }
    let by_creation = order == ProjectOrder::CreatedAt;
    let at = |thread: &ListThread| match thread.authored_at {
        _ if by_creation => thread.created_at,
        Some(at) => at.unwrap_or(thread.created_at),
        None => thread.message_at.unwrap_or(thread.updated_at),
    };
    let mut latest: HashMap<String, i64> = HashMap::new();
    for thread in threads.iter().filter(|thread| !thread.archived) {
        let held = latest.entry(format!("{}/{}", thread.environment(), thread.project)).or_insert(i64::MIN);
        *held = (*held).max(at(thread));
    }
    let of_group = |group: &ProjectGroup| {
        let own = |at: &usize| if by_creation { projects[*at].created_at } else { projects[*at].updated_at };
        group.projects.iter().filter_map(|key| latest.get(key)).max().copied().or_else(|| group.members.iter().map(own).max()).unwrap_or(i64::MIN)
    };

    groups.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| of_group(b).cmp(&of_group(a))).then_with(|| compare(&a.label, &b.label)));
}
