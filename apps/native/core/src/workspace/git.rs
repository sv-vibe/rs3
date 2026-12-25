//! `GitActionsControl.logic.ts` and the status part of `packages/shared/src/git.ts`.
use rs3_wire::generated::{
    GitStackedAction as Action, PullRequestState, VcsRefreshStatusResult as Status, VcsStatusLocalResult as Local, VcsStatusRemoteResult as Remote, VcsStatusStreamEvent as Event, WorkingTree,
};

/// The status after one event of its stream.
pub fn apply(current: Option<Status>, event: Event) -> Option<Status> {
    match event {
        Event::Snapshot(event) => Some(merge(event.local, event.remote)),
        Event::LocalUpdated(event) => Some(merge(event.local, current.map(remote_part))),
        Event::RemoteUpdated(event) => Some(merge(current.map_or_else(empty, local_part), event.remote)),
        Event::Unknown(_) => current,
    }
}

fn merge(local: Local, remote: Option<Remote>) -> Status {
    let remote = remote.unwrap_or(Remote { ahead_count: 0, ahead_of_default_count: Some(0), behind_count: 0, has_upstream: false, pr: None, refs_revision: None });
    Status {
        ahead_count: remote.ahead_count,
        ahead_of_default_count: remote.ahead_of_default_count,
        behind_count: remote.behind_count,
        branch_changes: local.branch_changes,
        has_primary_remote: local.has_primary_remote,
        has_upstream: remote.has_upstream,
        has_working_tree_changes: local.has_working_tree_changes,
        head_sha: local.head_sha,
        is_default_ref: local.is_default_ref,
        is_repo: local.is_repo,
        pr: remote.pr,
        ref_name: local.ref_name,
        refs_digest: None,
        refs_revision: remote.refs_revision,
        source_control_provider: local.source_control_provider,
        working_tree: local.working_tree,
    }
}

fn remote_part(status: Status) -> Remote {
    Remote {
        ahead_count: status.ahead_count,
        ahead_of_default_count: status.ahead_of_default_count,
        behind_count: status.behind_count,
        has_upstream: status.has_upstream,
        pr: status.pr,
        refs_revision: status.refs_revision,
    }
}

fn local_part(status: Status) -> Local {
    Local {
        branch_changes: status.branch_changes,
        has_primary_remote: status.has_primary_remote,
        has_working_tree_changes: status.has_working_tree_changes,
        head_sha: status.head_sha,
        is_default_ref: status.is_default_ref,
        is_repo: status.is_repo,
        ref_name: status.ref_name,
        source_control_provider: status.source_control_provider,
        working_tree: status.working_tree,
    }
}

fn empty() -> Local {
    Local {
        branch_changes: None,
        has_primary_remote: false,
        has_working_tree_changes: false,
        head_sha: None,
        is_default_ref: false,
        is_repo: true,
        ref_name: None,
        source_control_provider: None,
        working_tree: WorkingTree { deletions: 0, file_count: None, files: vec![], files_digest: None, files_omitted: None, insertions: 0, root_path: None },
    }
}

/// What a forge calls a change request.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Term {
    pub short: &'static str,
    pub long: &'static str,
}

pub fn term(status: Option<&Status>) -> Term {
    match status.and_then(|status| status.source_control_provider.as_ref()).map(|provider| provider.kind.as_str()) {
        None | Some("gitlab") => Term { short: "MR", long: "merge request" },
        Some(_) => Term { short: "change request", long: "change request" },
    }
}

fn has_open_request(status: &Status) -> bool {
    status.pr.as_ref().is_some_and(|pr| pr.state == PullRequestState::Open)
}

fn has_default_delta(status: &Status) -> bool {
    status.ahead_of_default_count.unwrap_or(status.ahead_count) > 0
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Commit,
    Push,
    Request,
}

/// One entry of the git actions menu, and why it cannot be used now.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub kind: Kind,
    pub label: String,
    pub disabled: Option<String>,
}

/// `buildMenuItems` with `getMenuActionDisabledReason`.
pub fn menu(status: Option<&Status>, busy: bool) -> Vec<Entry> {
    let Some(status) = status else { return vec![] };
    let term = term(Some(status));
    let (has_branch, behind, remote) = (status.ref_name.is_some(), status.behind_count > 0, status.has_primary_remote);
    let reason = |allowed: bool, reasons: &[(bool, String)], otherwise: String| {
        if allowed && !busy {
            None
        } else if busy {
            Some("Git action in progress.".to_owned())
        } else {
            Some(reasons.iter().find(|(applies, _)| *applies).map_or(otherwise, |(_, reason)| reason.clone()))
        }
    };
    let changes = status.has_working_tree_changes;
    let commit = Entry {
        kind: Kind::Commit,
        label: "Commit".into(),
        disabled: reason(changes, &[(!changes, "Worktree is clean. Make changes before committing.".into())], "Commit is currently unavailable.".into()),
    };
    if !remote {
        return vec![commit];
    }
    let ahead = status.ahead_count > 0;
    let push = Entry {
        kind: Kind::Push,
        label: "Push".into(),
        disabled: reason(
            has_branch && !behind && ahead,
            &[
                (!has_branch, "Detached HEAD: check out a branch before pushing.".into()),
                (behind, "Branch is behind upstream. Pull/rebase before pushing.".into()),
                (!ahead, "No local commits to push.".into()),
            ],
            "Push is currently unavailable.".into(),
        ),
    };
    if has_open_request(status) {
        return vec![commit, push];
    }
    let (delta, long) = (has_default_delta(status), term.long);
    let request = Entry {
        kind: Kind::Request,
        label: format!("Create {}", term.short),
        disabled: reason(
            has_branch && delta && !behind,
            &[
                (!has_branch, format!("Detached HEAD: check out a branch before creating a {long}.")),
                (!delta, format!("No local commits to include in a {long}.")),
                (behind, format!("Branch is behind upstream. Pull/rebase before creating a {long}.")),
            ],
            format!("Create {long} is currently unavailable."),
        ),
    };
    vec![commit, push, request]
}

#[derive(Clone, Debug, PartialEq)]
pub enum Quick {
    Run(Action),
    Pull,
    Publish,
    /// Nothing to do; says why.
    Hint(&'static str),
    HintText(String),
}

/// `resolveQuickAction`: the one action offered without opening the menu.
pub fn quick(status: Option<&Status>, busy: bool) -> (String, Quick) {
    let commit = |hint| ("Commit".to_owned(), Quick::Hint(hint));
    if busy {
        return commit("Git action in progress.");
    }
    let Some(status) = status else { return commit("Git status is unavailable.") };
    let term = term(Some(status));
    let run = |label: String, action| (label, Quick::Run(action));
    let (open, ahead, behind, remote, default) = (has_open_request(status), status.ahead_count > 0, status.behind_count > 0, status.has_primary_remote, status.is_default_ref);
    if status.ref_name.is_none() {
        return ("Commit".into(), Quick::HintText(format!("Create and checkout a ref before pushing or opening a {}.", term.long)));
    }
    if status.has_working_tree_changes {
        return match () {
            _ if behind || !remote => run("Commit".into(), Action::Commit),
            _ if open || default => run("Commit & push".into(), Action::CommitPush),
            _ => run(format!("Commit, push & {}", term.short), Action::CommitPushPr),
        };
    }
    let publish = || ("Publish repository".to_owned(), Quick::Publish);
    let push = || if open || default { run("Push".into(), Action::Push) } else { run(format!("Push & create {}", term.short), Action::CreatePr) };
    const CURRENT: &str = "Branch is up to date. No action needed.";
    if !status.has_upstream {
        return match () {
            _ if !remote => publish(),
            _ if ahead => push(),
            _ if open => commit(CURRENT),
            _ => ("Push".into(), Quick::Hint("No local commits to push.")),
        };
    }
    match () {
        _ if ahead && behind => ("Sync ref".into(), Quick::Hint("Branch has diverged from upstream. Rebase/merge first.")),
        _ if behind => ("Pull".into(), Quick::Pull),
        _ if ahead && !remote => publish(),
        _ if ahead => push(),
        _ if open => commit(CURRENT),
        _ if has_default_delta(status) && !default && !remote => publish(),
        _ if has_default_delta(status) && !default => run(format!("Create {}", term.short), Action::CreatePr),
        _ => commit(CURRENT),
    }
}

pub fn needs_default_confirmation(action: &Action, is_default: bool) -> bool {
    is_default && matches!(action, Action::Push | Action::CreatePr | Action::CommitPush | Action::CommitPushPr)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Confirmation {
    pub title: String,
    pub description: String,
    pub proceed: String,
}

/// `resolveDefaultBranchActionDialogCopy`.
pub fn default_branch_copy(action: &Action, branch: &str, commits: bool, term: Term) -> Confirmation {
    let Term { short, long } = term;
    let choice = "You can continue on this ref or create a feature ref and run the same action there.";
    let (title, does, proceed) = match (matches!(action, Action::Push | Action::CommitPush), commits) {
        (true, true) => ("Commit & push to default ref?".into(), format!("commit and push changes on \"{branch}\""), format!("Commit & push to {branch}")),
        (true, false) => ("Push to default ref?".into(), format!("push local commits on \"{branch}\""), format!("Push to {branch}")),
        (false, true) => (format!("Commit, push & create {short} from default ref?"), format!("commit, push, and create a {long} on \"{branch}\""), format!("Commit, push & create {short}")),
        (false, false) => (format!("Push & create {short} from default ref?"), format!("push local commits and create a {long} on \"{branch}\""), format!("Push & create {short}")),
    };
    Confirmation { title, description: format!("This action will {does}. {choice}"), proceed }
}

/// `resolveFeatureBranchUnavailableReason`: the server names a feature branch after the commit it makes.
pub fn feature_branch_refusal(action: &Action, branch: &str, has_changes: bool) -> Option<String> {
    let rest = format!("so a feature branch can't be named. Create a branch yourself or continue on {branch}.");
    if !has_changes {
        return Some(format!("There are no changes to commit, {rest}"));
    }
    matches!(action, Action::Push | Action::CreatePr).then(|| format!("This action doesn't commit your changes, {rest}"))
}

/// `resolveLiveThreadBranchUpdate`: the branch to record for a thread whose checkout moved.
pub fn live_branch(recorded: Option<&str>, status: &Status) -> Option<String> {
    let now = status.ref_name.as_deref()?;
    let keeps = |recorded: &str| recorded == now || !super::branches::is_temporary(recorded) && super::branches::is_temporary(now);
    (!recorded.is_some_and(keeps)).then(|| now.to_owned())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Totals {
    pub insertions: i64,
    pub deletions: i64,
    /// What the counts compare against; none for uncommitted changes.
    pub base: Option<String>,
}

/// `resolveChangesTotals` without a diff panel's own comparison.
pub fn totals(status: &Status) -> Totals {
    let tree = Totals { insertions: status.working_tree.insertions, deletions: status.working_tree.deletions, base: None };
    let some = |totals: &Totals| totals.insertions > 0 || totals.deletions > 0;
    match status.branch_changes.as_ref().map(|branch| Totals { insertions: branch.insertions, deletions: branch.deletions, base: branch.base_ref.clone() }) {
        Some(branch) if some(&branch) || !some(&tree) => branch,
        _ => tree,
    }
}

/// `formatGitActionElapsed`.
pub fn elapsed(started: i64, now: i64) -> String {
    let seconds = ((now - started) / 1000).max(0);
    if seconds < 60 { format!("{seconds}s") } else { format!("{}m {}s", seconds / 60, seconds % 60) }
}
