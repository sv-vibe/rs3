//! `threadRepositories.ts`: the repositories of a project that spans several.
use super::paths;
use rs3_wire::generated::{OrchestrationV2Checkpoint as Checkpoint, OrchestrationV2CheckpointScope as Scope, TaskFolder, WorkspaceFolder as Folder, WorkspaceFolderState as FolderState};
use std::collections::{HashMap, HashSet};

/// Up to this many, a new worktree takes all of a project's repositories by default.
const DEFAULT_MOST: usize = 8;
/// How many sections show before "Show N more".
pub const SHOWN: usize = 4;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Repository {
    /// The tracked folder.
    pub path: String,
    pub name: String,
}

fn is_inside(relative: &str, folder: &str) -> bool {
    relative != ".." && !relative.starts_with("../") && !if folder.starts_with('/') { relative.starts_with('/') } else { paths::is_absolute(relative) }
}

/// `worktreeRepositoryChoices`: what a new worktree thread can get a worktree of.
pub fn choices(folders: &[Folder]) -> Vec<Repository> {
    let usable = folders.iter().filter(|folder| folder.state == FolderState::Git && folder.has_commits != Some(false));
    usable.map(|folder| Repository { path: folder.path.clone(), name: folder.name.clone() }).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub selected: Vec<String>,
    pub label: String,
    /// The project has too many to take them all unasked.
    pub needs_choice: bool,
    /// What a launch sends; none leaves the choice to the server.
    pub sent: Option<Vec<String>>,
}

/// `resolveWorktreeRepositorySelection`. `choices` is none while they load.
pub fn select(choices: Option<&[Repository]>, chosen: Option<&[String]>) -> Selection {
    let Some(choices) = choices else {
        let chosen = chosen.map(<[String]>::to_vec);
        return Selection { selected: chosen.clone().unwrap_or_default(), label: "Repositories".into(), needs_choice: false, sent: chosen };
    };
    let takes_all = choices.len() <= DEFAULT_MOST;
    let selected: Vec<String> = choices.iter().map(|choice| &choice.path).filter(|path| chosen.map_or(takes_all, |chosen| chosen.contains(path))).cloned().collect();
    let needs_choice = chosen.is_none() && !takes_all;
    let label = match selected.len() {
        _ if needs_choice => "Choose repositories".into(),
        0 => "No repositories".into(),
        1 => "1 repository".into(),
        count if count == choices.len() => "All repositories".into(),
        count => format!("{count} repositories"),
    };
    Selection { sent: chosen.map(|_| selected.clone()), selected, label, needs_choice }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Origin {
    /// Added by the user, who can remove it again.
    Pinned,
    Changed,
    /// The thread's own worktree of it.
    Worktree,
}

/// A repository a thread shows git state and actions for.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub key: String,
    pub name: String,
    pub cwd: String,
    pub origin: Origin,
}

/// `threadChangedRepositories`: the most recently changed first, then by name.
pub fn changed(scopes: &[Scope], checkpoints: &[Checkpoint]) -> Vec<Section> {
    let mut last: HashMap<&str, i64> = HashMap::new();
    for checkpoint in checkpoints.iter().filter(|checkpoint| checkpoint.run_id.is_some()) {
        let at = last.entry(&checkpoint.scope_id).or_insert(-1);
        *at = checkpoint.ordinal_within_scope.max(*at);
    }
    let name = |scope: &Scope| scope.label.clone().unwrap_or_else(|| scope.cwd.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("").to_owned());
    let mut found: Vec<(i64, Section)> = scopes
        .iter()
        .filter_map(|scope| {
            let key = scope.repository_path.clone()?;
            Some((last.get(scope.id.as_str()).copied().unwrap_or(-1), Section { key, name: name(scope), cwd: scope.cwd.clone(), origin: Origin::Changed }))
        })
        .collect();
    found.sort_by(|(a_at, a), (b_at, b)| b_at.cmp(a_at).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then_with(|| a.key.cmp(&b.key)));
    found.into_iter().map(|(_, section)| section).collect()
}

/// `threadRepositorySections`, before the ones past [`SHOWN`] fold away. `cwd` is the thread's own
/// folder. `reaches_tracked` is false for a thread that works in a single worktree.
pub fn sections(changed: &[Section], pinned: &[Repository], cwd: Option<&str>, task: Option<&TaskFolder>, reaches_tracked: bool) -> Vec<Section> {
    let Some(task) = task else {
        let mut seen: HashSet<&str> = cwd.into_iter().collect();
        let pins = pinned.iter().filter(|_| reaches_tracked).map(|pin| Section { key: pin.path.clone(), name: pin.name.clone(), cwd: pin.path.clone(), origin: Origin::Pinned }).collect::<Vec<_>>();
        let mut sections = vec![];
        for section in pins.iter().chain(changed) {
            if seen.insert(section.key.as_str()) {
                sections.push(section.clone());
            }
        }
        return sections;
    };
    let own = |key: &str| task.repositories.iter().find(|repository| repository.repository_path == key);
    let first = changed.iter().filter_map(|section| own(&section.key));
    let mut seen = HashSet::new();
    let worktrees = first.chain(&task.repositories).filter(|repository| seen.insert(repository.repository_path.as_str())).map(|repository| Section {
        key: repository.repository_path.clone(),
        name: repository.name.clone(),
        cwd: repository.worktree_path.clone(),
        origin: Origin::Worktree,
    });
    let inside = changed.iter().filter(|section| own(&section.key).is_none() && paths::between(&task.root, &section.cwd).is_some_and(|relative| is_inside(&relative, &task.root)));
    worktrees.collect::<Vec<_>>().into_iter().chain(inside.cloned()).collect()
}

/// `pinnableThreadRepositories`, or for a task folder `addableTaskFolderRepositories`.
pub fn addable(folders: &[Folder], shown: &[Section], cwd: Option<&str>, task: Option<&TaskFolder>) -> Vec<Repository> {
    let taken = |path: &str| match task {
        Some(task) => path == task.project_root || task.repositories.iter().any(|repository| repository.repository_path == path),
        None => Some(path) == cwd || shown.iter().any(|section| section.key == path),
    };
    folders.iter().filter(|folder| folder.state == FolderState::Git && !taken(&folder.path)).map(|folder| Repository { path: folder.path.clone(), name: folder.name.clone() }).collect()
}
