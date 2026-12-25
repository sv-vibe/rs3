//! The projects and threads of one environment.
use super::changes::{RowChange, splice};
use rs3_wire::generated::{
    Location, OrchestrationProjectShell as Project, OrchestrationV2ShellSnapshot as WireShell,
    OrchestrationV2ShellStreamItem as StreamItem, OrchestrationV2SubscribeShellInput as SubscribeInput, OrchestrationV2ThreadShell as Thread,
    OrchestrationV2ThreadShellPatch as Patch, RepositoryIdentity,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ShellStatus {
    #[default]
    Empty,
    Cached,
    Synchronizing,
    Live,
}

/// The rows, the cursor they include and the event log it counts in. Also the cached form.
pub type Shell = WireShell;

/// What to redraw: edits to the projects and to the threads, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShellChanges {
    pub projects: Vec<RowChange>,
    pub threads: Vec<RowChange>,
    pub status: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ShellState {
    shell: Option<Shell>,
    status: ShellStatus,
    error: Option<String>,
    /// Threads the server said are gone since the last snapshot, with the event that said so. A row
    /// that a snapshot leaves out is not one of them: snapshots omit idle subagents and older
    /// settled threads. Code that deletes data must look here, or ask the server.
    removed: HashMap<String, i64>,
    /// Grows with each whole snapshot. Rows read separately for an older one may be out of date.
    generation: u64,
    receiving: bool,
    awaiting_marker: bool,
    /// The marker of a replay also vouches for events that changed no row.
    is_replay: bool,
    /// These rows began as a whole snapshot, and neither the server nor a patch contradicted them since.
    can_resume: bool,
    changes: ShellChanges,
}

impl ShellState {
    pub fn from_saved(shell: Shell) -> Self {
        Self { shell: Some(shell), status: ShellStatus::Cached, can_resume: true, ..Self::default() }
    }
    pub fn shell(&self) -> Option<&Shell> {
        self.shell.as_ref()
    }
    pub fn status(&self) -> ShellStatus {
        self.status
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn removed(&self) -> &HashMap<String, i64> {
        &self.removed
    }
    pub fn take_changes(&mut self) -> ShellChanges {
        std::mem::take(&mut self.changes)
    }

    fn set_status(&mut self, status: ShellStatus, error: Option<String>) {
        self.changes.status |= self.status != status || self.error != error;
        self.status = status;
        self.error = error;
    }

    /// Starts an attempt. Pass `may_resume` false for rows from another server build, with other
    /// omissions, or older than 12 hours: a replay does not bring such rows up to date.
    pub fn subscribe(&mut self, may_resume: bool, omit_idle_subagents: bool, omit_older_settled: bool) -> SubscribeInput {
        self.receiving = true;
        self.awaiting_marker = true;
        self.set_status(ShellStatus::Synchronizing, None);
        let held = self.shell.as_ref().filter(|_| may_resume && self.can_resume);
        self.is_replay = held.is_some();
        SubscribeInput {
            after_sequence: held.map(|shell| shell.snapshot_sequence),
            // The number counts in this log only. A restored database hands out the same numbers again.
            event_log_id: held.and_then(|shell| shell.event_log_id.clone()),
            accept_shell_deltas: Some(true),
            compact_ids: Some(true),
            compact_shell: Some(true),
            http_snapshot_fallback: None,
            known_project_identities: None,
            omit_idle_subagents: omit_idle_subagents.then_some(true),
            omit_older_settled: omit_older_settled.then_some(true),
            request_completion_marker: Some(true),
        }
    }

    pub fn disconnected(&mut self) {
        self.receiving = false;
        self.awaiting_marker = false;
        self.set_status(if self.shell.is_some() { ShellStatus::Cached } else { ShellStatus::Empty }, self.error.clone());
    }

    pub fn failed(&mut self, error: String) {
        self.error = Some(error);
        self.changes.status = true;
        self.disconnected();
    }

    /// Applies a batch from the stream. True means the rows need a new snapshot: `subscribe` again.
    #[must_use]
    pub fn receive(&mut self, items: Vec<StreamItem>) -> bool {
        if !self.receiving {
            return false;
        }
        let mut deltas = Vec::new();
        for item in items {
            match item {
                StreamItem::SnapshotRequired(_) => return self.refuse(),
                StreamItem::Synchronized(marker) => {
                    if !self.apply_deltas(std::mem::take(&mut deltas)) {
                        return self.refuse();
                    }
                    let Some(shell) = &mut self.shell else { return self.refuse() };
                    if self.is_replay && self.awaiting_marker {
                        shell.snapshot_sequence = shell.snapshot_sequence.max(marker.through_sequence.unwrap_or(0));
                    }
                    if marker.event_log_id.is_some() {
                        shell.event_log_id = marker.event_log_id;
                    }
                    self.awaiting_marker = false;
                    // A replay that caught up is as current as a snapshot.
                    self.generation = self.generation.max(1);
                    self.set_status(ShellStatus::Live, None);
                }
                StreamItem::Snapshot(snapshot) => {
                    if !self.apply_deltas(std::mem::take(&mut deltas)) {
                        return self.refuse();
                    }
                    match snapshot.resolved_repository_identity_roots {
                        Some(roots) if self.shell.is_some() => self.enrich(snapshot.snapshot.projects, &roots),
                        roots => self.replace(snapshot.snapshot, roots.is_none()),
                    }
                    self.set_status(self.streaming_status(), None);
                }
                StreamItem::Unknown(_) => {}
                delta => deltas.push(delta),
            }
        }
        if !self.apply_deltas(deltas) {
            return self.refuse();
        }
        false
    }

    fn refuse(&mut self) -> bool {
        self.can_resume = false;
        self.receiving = false;
        true
    }

    fn streaming_status(&self) -> ShellStatus {
        if self.awaiting_marker { ShellStatus::Synchronizing } else { ShellStatus::Live }
    }

    fn replace(&mut self, mut next: Shell, is_whole: bool) {
        let empty = (Vec::new(), Vec::new());
        let (projects, threads) = self.shell.as_ref().map_or((&empty.0, &empty.1), |shell| (&shell.projects, &shell.threads));
        for project in &mut next.projects {
            if let Some(held) = projects.iter().find(|held| held.id == project.id) {
                keep_identity(held, project);
            }
        }
        splice(projects, &next.projects, |a, b| a.id == b.id, PartialEq::eq, &mut self.changes.projects);
        splice(threads, &next.threads, |a, b| a.id == b.id, PartialEq::eq, &mut self.changes.threads);
        self.shell = Some(next);
        if is_whole {
            self.removed.clear();
            self.generation += 1;
            self.can_resume = true;
            self.is_replay = false;
        }
    }

    /// A later snapshot that only fills in repository identities. Its rows and cursor say nothing new.
    fn enrich(&mut self, projects: Vec<Project>, resolved_roots: &[String]) {
        let Some(shell) = &mut self.shell else { return };
        let next: HashMap<String, Project> = projects.into_iter().map(|project| (project.id.clone(), project)).collect();
        for (index, project) in shell.projects.iter_mut().enumerate() {
            let Some(found) = next.get(&project.id).filter(|found| found.workspace_root == project.workspace_root) else { continue };
            let fills_in = identity(project).is_none() && identity(found).is_some();
            if (fills_in || resolved_roots.contains(&project.workspace_root)) && project.repository_identity != found.repository_identity {
                project.repository_identity.clone_from(&found.repository_identity);
                self.changes.projects.push(RowChange::Updated(index));
            }
        }
    }

    /// Applies all of them. False means a patch does not fit these rows; the cursor then still names
    /// the last event they include.
    fn apply_deltas(&mut self, deltas: Vec<StreamItem>) -> bool {
        let Some(shell) = &mut self.shell else { return true };
        if deltas.is_empty() {
            return true;
        }
        if lacks_patched_thread(shell, &deltas) {
            return false;
        }
        for delta in deltas {
            let Some(sequence) = sequence_of(&delta).filter(|&sequence| sequence > shell.snapshot_sequence) else { continue };
            match delta {
                StreamItem::ProjectUpdated(delta) => {
                    let mut project = delta.project;
                    let index = shell.projects.iter().position(|held| held.id == project.id);
                    if let Some(index) = index {
                        keep_identity(&shell.projects[index], &mut project);
                    }
                    set_row(&mut shell.projects, index, project, &mut self.changes.projects);
                }
                StreamItem::ProjectRemoved(delta) => remove_row(&mut shell.projects, |project| project.id == delta.project_id, &mut self.changes.projects),
                StreamItem::ThreadUpdated(delta) if delta.location == Location::Active => {
                    shell.archived_threads.retain(|held| held.id != delta.thread.id);
                    let index = shell.threads.iter().position(|held| held.id == delta.thread.id);
                    set_row(&mut shell.threads, index, delta.thread, &mut self.changes.threads);
                }
                StreamItem::ThreadPatched(delta) if delta.location == Location::Active => {
                    shell.archived_threads.retain(|held| held.id != delta.thread_id);
                    let index = shell.threads.iter().position(|held| held.id == delta.thread_id);
                    let Some(patched) = index.and_then(|index| patched(&shell.threads[index], &delta.patch)) else { return false };
                    set_row(&mut shell.threads, index, patched, &mut self.changes.threads);
                }
                // The archive has its own query; a thread that moved there leaves this list.
                StreamItem::ThreadUpdated(_) | StreamItem::ThreadPatched(_) | StreamItem::ThreadRemoved(_) => {
                    let id = thread_of(&delta).unwrap_or_default();
                    shell.archived_threads.retain(|held| held.id != id);
                    remove_row(&mut shell.threads, |thread| thread.id == id, &mut self.changes.threads);
                    if matches!(delta, StreamItem::ThreadRemoved(_)) {
                        self.removed.insert(id.to_owned(), sequence);
                    }
                }
                _ => {}
            }
            shell.snapshot_sequence = sequence;
        }
        self.set_status(self.streaming_status(), None);
        true
    }
}

fn sequence_of(delta: &StreamItem) -> Option<i64> {
    Some(match delta {
        StreamItem::Cursor(delta) => delta.sequence,
        StreamItem::ProjectUpdated(delta) => delta.sequence,
        StreamItem::ProjectRemoved(delta) => delta.sequence,
        StreamItem::ThreadUpdated(delta) => delta.sequence,
        StreamItem::ThreadPatched(delta) => delta.sequence,
        StreamItem::ThreadRemoved(delta) => delta.sequence,
        _ => return None,
    })
}

fn thread_of(delta: &StreamItem) -> Option<&str> {
    match delta {
        StreamItem::ThreadUpdated(delta) => Some(&delta.thread.id),
        StreamItem::ThreadPatched(delta) => Some(&delta.thread_id),
        StreamItem::ThreadRemoved(delta) => Some(&delta.thread_id),
        _ => None,
    }
}

fn lacks_patched_thread(shell: &Shell, deltas: &[StreamItem]) -> bool {
    if !deltas.iter().any(|delta| matches!(delta, StreamItem::ThreadPatched(_))) {
        return false;
    }
    let mut held: HashSet<&str> = shell.threads.iter().map(|thread| thread.id.as_str()).collect();
    let mut sequence = shell.snapshot_sequence;
    for delta in deltas {
        let Some(next) = sequence_of(delta).filter(|&next| next > sequence) else { continue };
        sequence = next;
        let Some(id) = thread_of(delta) else { continue };
        match delta {
            StreamItem::ThreadUpdated(delta) if delta.location == Location::Active => held.insert(id),
            StreamItem::ThreadPatched(delta) if delta.location == Location::Active => {
                if !held.contains(id) {
                    return true;
                }
                false
            }
            _ => held.remove(id),
        };
    }
    false
}

fn set_row<T: PartialEq>(rows: &mut Vec<T>, index: Option<usize>, row: T, changes: &mut Vec<RowChange>) {
    match index {
        Some(index) if rows[index] == row => {}
        Some(index) => {
            rows[index] = row;
            changes.push(RowChange::Updated(index));
        }
        None => {
            changes.push(RowChange::Replaced { at: rows.len(), removed: 0, added: 1 });
            rows.push(row);
        }
    }
}

fn remove_row<T>(rows: &mut Vec<T>, is_gone: impl Fn(&T) -> bool, changes: &mut Vec<RowChange>) {
    if let Some(index) = rows.iter().position(is_gone) {
        rows.remove(index);
        changes.push(RowChange::Replaced { at: index, removed: 1, added: 0 });
    }
}

/// The row with the fields the patch carries, null included. None when the result cannot be read.
fn patched(thread: &Thread, patch: &Patch) -> Option<Thread> {
    let mut row = serde_json::to_value(thread).ok()?;
    let Value::Object(fields) = serde_json::to_value(patch).ok()? else { return None };
    row.as_object_mut()?.extend(fields);
    serde_json::from_value(row).ok()
}

fn identity(project: &Project) -> Option<&RepositoryIdentity> {
    project.repository_identity.as_ref()?.as_ref()
}

/// Identities resolve after the project loads, so a change to a project can arrive without one.
fn keep_identity(held: &Project, next: &mut Project) {
    if identity(next).is_none() && identity(held).is_some() && held.workspace_root == next.workspace_root {
        next.repository_identity.clone_from(&held.repository_identity);
    }
}
