//! What a project inherits and overrides. Ports `packages/shared/src/projectSettings.ts`.
use std::collections::HashMap;

use serde_json::{Value, json};

use super::{Object, contract, object};

/// Where a project's value of a setting comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Environment,
    Project,
    /// The repository's rs3.json.
    File,
}

#[derive(Clone, Debug)]
pub struct Resolved {
    pub settings: Value,
    /// Settings that do not come from the environment.
    pub sources: HashMap<String, Source>,
}

impl Resolved {
    pub fn source(&self, key: &str) -> Source {
        self.sources.get(key).copied().unwrap_or(Source::Environment)
    }
}

/// `file` is the repository's rs3.json, if it was read; `Some(Null)` when it has none.
pub fn resolve(settings: &Value, project: Option<&str>, file: Option<&Value>) -> Resolved {
    let mut resolved = resolve_overrides(settings, project);
    let Some(file) = file else { return resolved };
    for (key, backed) in &contract().project_file {
        if !resolved.settings[key].is_null() {
            continue;
        }
        let found = &file[&backed.field];
        if !found.is_null() {
            resolved.sources.insert(key.clone(), Source::File);
        }
        resolved.settings[key] = if found.is_null() { backed.built_in.clone() } else { found.clone() };
    }
    resolved
}

fn resolve_overrides(settings: &Value, project: Option<&str>) -> Resolved {
    let mut resolved = Resolved { settings: settings.clone(), sources: HashMap::new() };
    let Some(project) = project else { return resolved };
    let Some(overrides) = settings["projectSettingsOverrides"][project].as_object().filter(|overrides| !overrides.is_empty()) else { return resolved };
    for key in &contract().project {
        let Some(value) = overrides.get(key) else { continue };
        let value = match key.as_str() {
            "mcpServers" => merge_servers(&settings[key], value),
            "disabledSkills" => merge_skills(&settings[key], value),
            "textGenerationModelSelection" | "sourceControlWriterModelSelection" if !value.is_null() && !can_write_text(settings, Some(project), instance(value)) => continue,
            "reviewGuideModelSelection" | "defaultModelSelection" if !value.is_null() && !provider_enabled(settings, Some(project), instance(value)) => continue,
            "defaultModelSelection" if !value.is_null() && is_hidden(settings, value) => continue,
            _ => value.clone(),
        };
        resolved.settings[key] = value;
        resolved.sources.insert(key.clone(), Source::Project);
    }
    let text = instance(&resolved.settings["textGenerationModelSelection"]).to_owned();
    if !can_write_text(settings, Some(project), &text)
        && let Some(fallback) = fallback_text_model(settings, project, &resolved.settings["defaultModelSelection"])
    {
        resolved.settings["textGenerationModelSelection"] = fallback;
    }
    resolved
}

fn instance(selection: &Value) -> &str {
    selection["instanceId"].as_str().unwrap_or_default()
}

/// Whether the environment, or this project, lets an instance run.
pub fn provider_enabled(settings: &Value, project: Option<&str>, instance: &str) -> bool {
    let own = project.map(|project| &settings["projectSettingsOverrides"][project]["providerInstances"][instance]["enabled"]);
    if let Some(enabled) = own.and_then(Value::as_bool) {
        return enabled;
    }
    match settings["providerInstances"].get(instance) {
        Some(config) => config["enabled"] != false && config["config"]["enabled"] != false,
        None => instance == "opencode",
    }
}

pub fn can_write_text(settings: &Value, project: Option<&str>, instance: &str) -> bool {
    match settings["textGenerators"].get(instance) {
        Some(generator) => generator["enabled"] != false,
        None => provider_enabled(settings, project, instance),
    }
}

/// The ids of an instance's custom models.
pub fn custom_models(instance: &Value) -> Vec<String> {
    let mut found = Vec::new();
    for model in instance["config"]["customModels"].as_array().into_iter().flatten() {
        let slug = model.as_str().or(model["slug"].as_str()).unwrap_or_default().trim();
        if !slug.is_empty() && !found.iter().any(|known| known == slug) {
            found.push(slug.to_owned());
        }
    }
    found
}

fn is_hidden(settings: &Value, selection: &Value) -> bool {
    let (instance, model) = (instance(selection), &selection["model"]);
    let hidden = settings["providerModelPreferences"][instance]["hiddenModels"].as_array().is_some_and(|hidden| hidden.contains(model));
    hidden && !custom_models(&settings["providerInstances"][instance]).iter().any(|custom| model == custom)
}

fn fallback_text_model(settings: &Value, project: &str, default: &Value) -> Option<Value> {
    let instances = settings["providerInstances"].as_object();
    let is_ours = |id: &str| settings["providerInstances"].get(id).is_none_or(|held| held["driver"] == "opencode");
    let others = instances.into_iter().flatten().filter(|(_, held)| held["driver"] == "opencode").map(|(id, _)| id.as_str());
    let id = std::iter::once("opencode").chain(others).find(|id| is_ours(id) && provider_enabled(settings, Some(project), id))?;
    let is_custom = instance(default) == id && custom_models(&settings["providerInstances"][id]).iter().any(|custom| default["model"] == *custom);
    Some(if is_custom { default.clone() } else { json!({ "instanceId": id, "model": "default" }) })
}

/// A project's entry with a transport adds or replaces a server; one without only switches the inherited one.
fn merge_servers(environment: &Value, project: &Value) -> Value {
    let mut merged = object(environment);
    for (name, entry) in project.as_object().into_iter().flatten() {
        if !entry["transport"].is_null() {
            merged.insert(name.clone(), json!({ "enabled": entry["enabled"], "transport": entry["transport"] }));
        } else if let Some(inherited) = merged.get_mut(name) {
            inherited["enabled"] = entry["enabled"].clone();
        }
    }
    merged.into()
}

fn merge_skills(environment: &Value, project: &Value) -> Value {
    let mut off: Vec<(String, String)> = environment.as_array().into_iter().flatten().filter_map(Value::as_str).map(|name| (name.to_lowercase(), name.to_owned())).collect();
    for (name, switched_off) in project.as_object().into_iter().flatten() {
        let key = name.to_lowercase();
        if switched_off != true {
            off.retain(|(held, _)| *held != key);
        } else if !off.iter().any(|(held, _)| *held == key) {
            off.push((key, name.clone()));
        }
    }
    let mut names: Vec<String> = off.into_iter().map(|(_, name)| name).collect();
    // As JavaScript sorts: by UTF-16 units.
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    names.into()
}

pub const CLEANUP_RULES: [&str; 6] = ["worktreeKeepWhen", "worktreeAfterDays", "worktreeSettledAfterDays", "worktreeOnMerge", "worktreeOnDelete", "worktreeUnchanged"];

/// The worktree cleanup in force.
pub fn worktree_cleanup(settings: &Value, project: Option<&str>) -> Object {
    let policy = resolve(settings, project, None).settings["worktreeCleanup"].clone();
    if policy["mode"] == "custom" {
        return object(&policy["rules"]);
    }
    let stored = &settings["storageCleanup"];
    let is_off = policy["mode"] == "off";
    CLEANUP_RULES
        .iter()
        .map(|rule| {
            let off = if rule.ends_with("Days") { Value::Null } else { false.into() };
            (rule.to_string(), if is_off && *rule != "worktreeKeepWhen" { off } else { stored[*rule].clone() })
        })
        .collect()
}

/// A project's overrides without these. Null when nothing is left.
pub fn cleared(settings: &Value, project: &str, keys: &[&str]) -> Value {
    let mut left = object(&settings["projectSettingsOverrides"][project]);
    left.retain(|key, _| !keys.contains(&key.as_str()));
    if left.is_empty() { Value::Null } else { left.into() }
}
