//! `contract.json`, which `core/gen/settings.mjs` writes from the product's contract.
use std::{collections::BTreeMap, sync::LazyLock};

use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Contract {
    /// Default settings of an environment.
    pub server: Value,
    /// Default settings of a device.
    pub client: Value,
    /// Settings a project may override.
    pub project: Vec<String>,
    /// Those of them where null is a value of its own.
    pub project_nullable: Vec<String>,
    pub project_file: BTreeMap<String, FileBacked>,
    pub background_activity: BTreeMap<String, Value>,
    pub scopes: Vec<Scope>,
    pub standard_scopes: Vec<String>,
    /// Each command and its name.
    pub keybinding_commands: Vec<(String, String)>,
    pub keybinding_defaults: Vec<Value>,
    pub keybinding_when: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileBacked {
    pub field: String,
    pub built_in: Value,
}

#[derive(Deserialize)]
pub struct Scope {
    pub scope: String,
    pub title: String,
    pub description: String,
}

static CONTRACT: LazyLock<Contract> = LazyLock::new(|| serde_json::from_str(include_str!("contract.json")).expect("checked by a test"));

pub fn contract() -> &'static Contract {
    &CONTRACT
}

impl Contract {
    pub fn is_project(&self, key: &str) -> bool {
        self.project.iter().any(|known| known == key)
    }

    pub fn is_server(&self, key: &str) -> bool {
        self.server.get(key).is_some() || matches!(key, "defaultThreadEnvMode" | "usageModelFilter")
    }

    pub fn is_client(&self, key: &str) -> bool {
        self.client.get(key).is_some()
    }

    pub fn default(&self, key: &str) -> &Value {
        self.server.get(key).or_else(|| self.client.get(key)).unwrap_or(&Value::Null)
    }
}
