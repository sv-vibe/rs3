//! What a terminal needs of the environment it runs in.
pub use super::commands::{describe, new_id};
use super::{Live, Remote};
use crate::model::split;
use rs3_core::{net::Environment, terminal::links::Host};
use serde_json::{Value, json};
use tokio::runtime::Handle;

pub const OPERATE: &str = "terminal:operate";
pub const READ: &str = "terminal:read";

/// The server's machine, as far as links in its output refer to it.
#[derive(Clone, Debug, Default)]
pub struct Machine {
    pub host: Host,
    /// The editors it can start, best first.
    pub editors: Vec<String>,
}

impl Machine {
    pub fn read(config: &Value) -> Self {
        let text = |key: &str| config[key].as_str().unwrap_or_default().to_owned();
        let editors = config["availableEditors"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned);
        Self { host: Host { name: text("hostname"), home: text("homeDirectory") }, editors: editors.collect() }
    }
}

/// Where a thread's terminals run.
#[derive(Clone)]
pub struct Place {
    pub environment: Environment,
    pub thread: String,
    pub root: String,
    pub worktree: Option<String>,
}

impl Place {
    pub fn folder(&self) -> &str {
        self.worktree.as_deref().unwrap_or(&self.root)
    }

    pub fn variables(&self) -> Value {
        match &self.worktree {
            Some(worktree) => json!({ "RS3_PROJECT_ROOT": self.root, "RS3_WORKTREE_PATH": worktree }),
            None => json!({ "RS3_PROJECT_ROOT": self.root }),
        }
    }
}

impl Remote {
    fn place(&self, thread: &str) -> Option<Place> {
        let state = self.shell.lock().unwrap();
        let shell = state.shell()?;
        let row = shell.threads.iter().find(|row| row.id == thread)?;
        let project = shell.projects.iter().find(|project| project.id == row.project_id)?;
        Some(Place { environment: self.environment.clone(), thread: thread.into(), root: project.workspace_root.clone(), worktree: row.worktree_path.clone() })
    }
}

impl Live {
    /// Nothing for a thread that has not started, or that is not known yet.
    pub fn place(&self, thread: &str) -> Option<Place> {
        self.remote(thread)?.place(split(thread).1)
    }

    pub fn environment(&self, thread: &str) -> Option<Environment> {
        Some(self.remote(thread)?.environment.clone())
    }

    pub fn machine(&self, thread: &str) -> Machine {
        self.remote(thread).map(|remote| remote.facts.lock().unwrap().machine.clone()).unwrap_or_default()
    }

    /// Whether this sign-in may do something. False until the server has said so.
    pub fn may(&self, thread: &str, permission: &str) -> bool {
        self.remote(thread).is_some_and(|remote| remote.facts.lock().unwrap().permissions.iter().flatten().any(|held| held == permission))
    }

    pub fn handle(&self) -> Handle {
        self.runtime.handle().clone()
    }

}
