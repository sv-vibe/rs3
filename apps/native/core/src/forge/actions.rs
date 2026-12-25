//! What can be done with a merge request, as `pullRequestActions.ts` and `pullRequestDetail.logic.ts` decide it.
use rs3_wire::generated::{PullRequestAction as Action, PullRequestCheck as Check, PullRequestCheckStatus as Status, PullRequestChecksState as Checks, PullRequestDetail as Detail, PullRequestMergeMethod as Method, PullRequestMergeability as Mergeability, PullRequestState as State, PullRequestUpdateMethod};

pub fn merge_methods(detail: &Detail) -> Vec<Method> {
    let can = &detail.merge_capabilities;
    let allowed = |method: &Method| match method {
        Method::Merge => can.merge,
        Method::Squash => can.squash,
        Method::Rebase => can.rebase,
        Method::FastForward => can.fast_forward == Some(true),
        Method::Other(_) => false,
    };
    detail.capabilities.merge_methods.iter().filter(|method| allowed(method)).cloned().collect()
}

pub fn update_methods(detail: &Detail) -> Vec<PullRequestUpdateMethod> {
    let allowed = |method: &PullRequestUpdateMethod| detail.viewer_permissions.update_methods.as_ref().is_some_and(|methods| methods.contains(method));
    detail.capabilities.update_methods.iter().flat_map(|methods| methods.iter()).filter(|method| allowed(method)).cloned().collect()
}

pub fn can(detail: &Detail, action: &Action) -> bool {
    if !detail.capabilities.actions.contains(action) || !detail.viewer_permissions.actions.contains(action) {
        return false;
    }
    let (open, conflicting) = (detail.state == State::Open, detail.mergeability == Mergeability::Conflicting);
    match action {
        Action::Reopen => detail.state == State::Closed,
        Action::Revert => detail.state == State::Merged,
        Action::DeleteBranch => !open && detail.capabilities.delete_branch == Some(true),
        _ if !open => false,
        Action::UpdateBranch => detail.base_comparison.as_ref().is_some_and(|base| base.as_str() == "behind") && detail.mergeability == Mergeability::Mergeable && !update_methods(detail).is_empty(),
        Action::ApproveWorkflows => detail.workflow_approvals_required.unwrap_or(0) > 0,
        Action::Ready => detail.is_draft,
        Action::Draft => !detail.is_draft,
        Action::Merge => !detail.is_draft && !conflicting && !merge_methods(detail).is_empty(),
        Action::EnableAutoMerge => !detail.is_draft && detail.auto_merge_enabled == Some(false) && !conflicting && !merge_methods(detail).is_empty(),
        Action::DisableAutoMerge => detail.auto_merge_enabled == Some(true),
        Action::Close => true,
        Action::Other(_) => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    Resolve,
    Ready,
    Merge,
    EnableAutoMerge,
    AutoMergeArmed,
    Merged,
    Closed,
}

/// The one step the page offers first.
pub fn primary(detail: &Detail) -> Option<Primary> {
    match detail.state {
        State::Merged => return Some(Primary::Merged),
        State::Closed => return Some(Primary::Closed),
        _ if detail.mergeability == Mergeability::Conflicting => return Some(Primary::Resolve),
        _ if detail.is_draft => return can(detail, &Action::Ready).then_some(Primary::Ready),
        _ if detail.auto_merge_enabled == Some(true) => return Some(Primary::AutoMergeArmed),
        _ if merge_methods(detail).is_empty() => return None,
        _ => {}
    }
    let waits = checks_state(&detail.checks).is_some_and(|state| state != Checks::Passing);
    if detail.auto_merge_enabled == Some(false) && waits && can(detail, &Action::EnableAutoMerge) {
        return Some(Primary::EnableAutoMerge);
    }
    can(detail, &Action::Merge).then_some(Primary::Merge)
}

pub fn checks_state(checks: &[Check]) -> Option<Checks> {
    let any = |statuses: &[Status]| checks.iter().any(|check| statuses.contains(&check.status));
    match () {
        _ if any(&[Status::Failure, Status::Cancelled]) => Some(Checks::Failing),
        _ if any(&[Status::Pending, Status::ActionRequired]) => Some(Checks::Pending),
        _ if any(&[Status::Success]) => Some(Checks::Passing),
        _ => None,
    }
}

pub fn summarize_checks(checks: &[Check]) -> String {
    let (total, count) = (checks.len(), |statuses: &[Status]| checks.iter().filter(|check| statuses.contains(&check.status)).count());
    let (failed, waiting, running, passed) = (count(&[Status::Failure, Status::Cancelled]), count(&[Status::ActionRequired]), count(&[Status::Pending]), count(&[Status::Success]));
    match () {
        _ if total == 0 => "No checks reported".into(),
        _ if failed > 0 => format!("{failed} of {total} failing"),
        _ if waiting > 0 => format!("{waiting} check{} awaiting action", if waiting == 1 { "" } else { "s" }),
        _ if running > 0 => format!("{running} of {total} running"),
        _ if passed == total => "All checks passed".into(),
        _ => format!("{passed} of {total} passing"),
    }
}
