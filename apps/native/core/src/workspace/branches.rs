//! `BranchToolbar.logic.ts` and the branch names of `packages/shared/src/git.ts`.
use super::paths;

const fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c' | '\x0b')
}

/// `isTemporaryWorktreeBranch`: a name the server gave a worktree until its thread has a title.
pub fn is_temporary(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    let Some(token) = name.strip_prefix("rs3") else { return false };
    let hex = |text: &str, length: usize| text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if let Some(token) = token.strip_prefix(['-', '/'])
        && hex(token, 8)
    {
        return true;
    }
    let Some(token) = token.strip_prefix('/') else { return false };
    let parts: Vec<&str> = token.split('-').collect();
    matches!(parts[..], [a, b, c, d, e] if hex(a, 8) && hex(b, 4) && hex(c, 4) && c.starts_with('4') && hex(d, 4) && d.starts_with(['8', '9', 'a', 'b']) && hex(e, 12))
}

/// `sanitizeNewRefName`.
pub fn sanitize(name: &str) -> String {
    name.split(is_space).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-")
}

/// `deriveLocalBranchNameFromRemoteRef`.
pub fn local_name<'a>(name: &'a str, remote: Option<&str>) -> &'a str {
    if let Some(rest) = remote.and_then(|remote| name.strip_prefix(remote)).and_then(|rest| rest.strip_prefix('/')) {
        return rest;
    }
    match name.find('/') {
        None | Some(0) => name,
        Some(at) if at == name.len() - 1 => name,
        Some(at) => &name[at + 1..],
    }
}

/// How a thread that has not started gets its folder.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Local,
    Worktree,
}

pub fn mode_label(mode: Mode) -> &'static str {
    if mode == Mode::Worktree { "New worktree" } else { "Current checkout" }
}

pub fn workspace_label(worktree: Option<&str>) -> &'static str {
    if worktree.is_some() { "Current worktree" } else { mode_label(Mode::Local) }
}

/// `resolveLockedWorkspaceLabel`: where a started thread works.
pub fn locked_label(worktree: Option<&str>, mode: Mode) -> String {
    match worktree {
        Some(path) => path.split(['/', '\\']).rfind(|part| !part.is_empty()).unwrap_or("Worktree").to_owned(),
        None if mode == Mode::Worktree => mode_label(mode).to_owned(),
        None => "Local checkout".to_owned(),
    }
}


/// `resolvePreviousWorktreeSeed`: the worktree the user worked in last.
pub fn previous_worktree(threads: impl Iterator<Item = (Option<String>, Option<String>, i64)>, current: Option<&str>) -> Option<(Option<String>, String)> {
    let mut latest: Option<(Option<String>, String, i64)> = None;
    for (branch, worktree, at) in threads {
        let Some(path) = worktree.filter(|path| !path.is_empty() && Some(path.as_str()) != current) else { continue };
        if latest.as_ref().is_none_or(|(_, _, newest)| at > *newest) {
            latest = Some((branch, path, at));
        }
    }
    latest.map(|(branch, path, _)| (branch, path))
}

pub fn previous_label(branch: Option<&str>) -> String {
    branch.map_or("Previous worktree".into(), |branch| format!("Previous worktree ({branch})"))
}

/// `resolveEffectiveEnvMode`.
pub fn effective_mode(worktree: Option<&str>, started: bool, draft: Mode, preparing: bool) -> Mode {
    let is_worktree = if started { worktree.is_some() || preparing } else { worktree.is_none() && draft == Mode::Worktree };
    if is_worktree { Mode::Worktree } else { Mode::Local }
}

/// `resolveDraftEnvModeAfterBranchChange`.
pub fn mode_after_branch(next: Option<&str>, current: Option<&str>, mode: Mode) -> Mode {
    if next.is_some() || mode == Mode::Worktree && current.is_none() { Mode::Worktree } else { Mode::Local }
}

/// `resolveBranchTriggerLabel`. `remote` is none while the ref's kind is unknown.
pub fn trigger_label(worktree: Option<&str>, mode: Mode, branch: Option<&str>, remote: Option<bool>, from_origin: bool) -> String {
    match branch {
        None => "Select ref".into(),
        Some(branch) if mode == Mode::Worktree && worktree.is_none() => {
            if from_origin && remote == Some(false) { format!("From {branch} (remote)") } else { format!("From {branch}") }
        }
        Some(branch) => branch.into(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub checkout: String,
    pub worktree: Option<String>,
    /// The ref is checked out there already, so nothing has to be switched.
    pub reuses: bool,
    pub stays: bool,
}

/// `resolveBranchSelectionTarget`.
pub fn selection_target(project: &str, checkout_root: Option<&str>, current: Option<&str>, claimed_by: Option<&str>, is_default: bool) -> Target {
    if let Some(path) = claimed_by.filter(|path| !path.is_empty()) {
        let is_project = match checkout_root {
            None => paths::relative_file(project, path).is_some(),
            Some(root) => paths::relative_file(root, path).as_deref() == Some("."),
        };
        let worktree = (!is_project).then(|| path.to_owned());
        return Target { checkout: path.into(), stays: worktree.as_deref() == current, worktree, reuses: true };
    }
    let worktree = current.filter(|_| !is_default).map(str::to_owned);
    Target { checkout: worktree.clone().unwrap_or(project.into()), stays: worktree.as_deref() == current, worktree, reuses: false }
}
