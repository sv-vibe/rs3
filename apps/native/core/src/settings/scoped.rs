//! Reads and changes settings across a scope. Ports `scopedSettings.ts`.
use std::collections::HashMap;

use serde_json::{Value, json};

use super::{
    Object, background, contract, object, patch,
    project::{self, Source},
    same,
    scope::{Kind, Scope},
};

/// One environment as the settings pages know it.
#[derive(Clone, Debug)]
pub struct Environment {
    pub id: String,
    pub label: String,
    pub is_connected: bool,
    pub version: Option<String>,
    /// None until its configuration arrived.
    pub settings: Option<Value>,
}

impl Environment {
    fn ready(&self) -> Option<&Value> {
        self.settings.as_ref().filter(|_| self.is_connected)
    }
}

/// One thing a row shows the value of: an environment, or a project on it.
#[derive(Clone, Debug)]
pub struct Target {
    pub environment: String,
    pub label: String,
    pub project: Option<String>,
    pub settings: Value,
    pub sources: HashMap<String, Source>,
}

/// `files` holds the rs3.json of checkouts by their key, once read; Null where there is none.
pub fn targets(scope: &Scope, environments: &[Environment], files: &HashMap<String, Value>) -> Vec<Target> {
    let target = |environment: &Environment, project: Option<&str>, file| {
        let resolved = project::resolve(environment.ready()?, project, file);
        Some(Target { environment: environment.id.clone(), label: environment.label.clone(), project: project.map(str::to_owned), settings: resolved.settings, sources: resolved.sources })
    };
    if scope.is_project() {
        let of = |checkout: &super::scope::Checkout| {
            let environment = environments.iter().find(|environment| environment.id == checkout.environment)?;
            target(environment, Some(&checkout.project), files.get(&checkout.key()))
        };
        return scope.checkouts.iter().filter_map(of).collect();
    }
    environments.iter().filter(|environment| scope.environments.contains(&environment.id)).filter_map(|environment| target(environment, None, None)).collect()
}

/// A row's part of an object setting: the fields it edits, or the whole value.
pub fn pick(value: &Value, fields: &[&str]) -> Value {
    match (value, fields) {
        (Value::Object(_), [field]) => value[*field].clone(),
        (Value::Object(_), [_, ..]) => fields.iter().map(|field| (field.to_string(), value[*field].clone())).collect::<Object>().into(),
        _ => value.clone(),
    }
}

pub fn is_mixed(targets: &[Target], keys: &[&str], fields: &[&str]) -> bool {
    let Some((first, rest)) = targets.split_first() else { return false };
    let part = |target: &Target, key: &str| pick(&target.settings[key], fields);
    rest.iter().any(|target| keys.iter().any(|key| !same(&part(first, key), &part(target, key))))
}

/// Where the shown value comes from; None when the targets differ in that.
pub fn source(targets: &[Target], keys: &[&str]) -> Option<Source> {
    let mut found: Vec<Source> = Vec::new();
    for target in targets {
        for key in keys.iter().filter(|key| contract().is_project(key)) {
            let source = target.sources.get(*key).copied().unwrap_or(Source::Environment);
            if !found.contains(&source) {
                found.push(source);
            }
        }
    }
    match found[..] {
        [] => Some(Source::Environment),
        [only] => Some(only),
        _ => None,
    }
}

/// For a row that edits some fields of an object setting, an override counts only when they differ.
pub fn changes_fields(own: &Value, inherited: &Value, fields: &[&str]) -> bool {
    fields.is_empty() || !same(&pick(own, fields), &pick(inherited, fields))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    pub environment: String,
    pub label: String,
    pub patch: Value,
    /// What the patch was planned over.
    pub previous: Value,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// For this device.
    pub client: Object,
    pub writes: Vec<Write>,
    pub refused: Option<String>,
}

/// What the user asked for. It is planned again over the newest settings before it is sent.
#[derive(Clone, Debug)]
pub enum Change {
    Set(Value),
    /// Drops a project's overrides of these keys, or only of some of their fields.
    Clear { keys: Vec<&'static str>, fields: Vec<&'static str> },
    /// The same for listed projects, from the scope of their environment.
    ClearProjects { projects: Vec<(String, String)>, keys: Vec<&'static str>, fields: Vec<&'static str> },
}

pub fn plan(scope: &Scope, environments: &[Environment], change: &Change, is_device_page: bool) -> Plan {
    match change {
        Change::Set(patch) => plan_set(scope, environments, patch, is_device_page),
        Change::Clear { keys, fields } => {
            let checkouts = scope.checkouts.iter().map(|checkout| (checkout.environment.as_str(), checkout.project.as_str()));
            let writes = override_writes(checkouts, environments, |settings, project| clear_fields(settings, project, keys, fields));
            let refused = writes.is_empty().then(|| "Connect the selected checkouts, or update their environments, to reset this override.".into());
            Plan { writes, refused, ..Plan::default() }
        }
        Change::ClearProjects { projects, keys, fields } => {
            let projects = projects.iter().map(|(environment, project)| (environment.as_str(), project.as_str()));
            let writes = override_writes(projects, environments, |settings, project| clear_fields(settings, project, keys, fields));
            let refused = writes.is_empty().then(|| "Connect the environments to reset these overrides.".into());
            Plan { writes, refused, ..Plan::default() }
        }
    }
}

fn override_writes<'a>(projects: impl Iterator<Item = (&'a str, &'a str)>, environments: &[Environment], next: impl Fn(&Value, &str) -> Value) -> Vec<Write> {
    let mut writes: Vec<Write> = Vec::new();
    for (id, project) in projects {
        let Some(environment) = environments.iter().find(|environment| environment.id == id) else { continue };
        let Some(settings) = environment.ready() else { continue };
        let entry = next(settings, project);
        match writes.iter_mut().find(|write| write.environment == id) {
            Some(write) => write.patch["projectSettingsOverrides"][project] = entry,
            None => writes.push(Write {
                environment: id.into(),
                label: environment.label.clone(),
                patch: json!({ "projectSettingsOverrides": { project: entry } }),
                previous: settings.clone(),
            }),
        }
    }
    writes
}

fn plan_set(scope: &Scope, environments: &[Environment], patch: &Value, is_device_page: bool) -> Plan {
    let known = contract();
    let (server, client): (Object, Object) = object(patch).into_iter().filter(|(key, _)| known.is_server(key) || known.is_client(key) || is_command(key)).partition(|(key, _)| known.is_server(key) || is_command(key));
    let refuses_client = scope.is_project() && !is_device_page;
    let cannot_scope = scope.is_project() && (refuses_client && !client.is_empty() || server.keys().any(|key| !known.is_project(key)));
    let client = if refuses_client { Object::new() } else { client };
    let writes = match scope.kind {
        _ if server.is_empty() || cannot_scope => vec![],
        Err(_) => vec![],
        Ok(Kind::Project | Kind::Checkout) => {
            let checkouts = scope.checkouts.iter().map(|checkout| (checkout.environment.as_str(), checkout.project.as_str()));
            override_writes(checkouts, environments, |settings, project| override_entry(settings, project, &server))
        }
        Ok(Kind::All | Kind::Environment) => environments
            .iter()
            .filter(|environment| scope.environments.contains(&environment.id))
            .filter_map(|environment| {
                let previous = environment.ready()?;
                Some(Write { environment: environment.id.clone(), label: environment.label.clone(), patch: with_cleanup_rules(previous, &server), previous: previous.clone() })
            })
            .collect(),
    };
    let refused = match &scope.kind {
        _ if !client.is_empty() || !writes.is_empty() || object(patch).is_empty() => None,
        Err(why) => Some(why.to_string()),
        _ if cannot_scope => Some("This setting is environment-wide and cannot be overridden by a project.".into()),
        Ok(Kind::Project | Kind::Checkout) => Some("Connect the selected checkouts, or update their environments, to save a project override.".into()),
        Ok(Kind::Environment) => Some(format!("Connect {} to save this setting.", scope.label)),
        Ok(Kind::All) => Some("Connect an environment to save this setting.".into()),
    };
    Plan { client, writes, refused }
}

/// Parts of a patch that name a change rather than a setting.
fn is_command(key: &str) -> bool {
    ["setModelFavorites", "setModelsHidden", "setProviderModelOrder", "setMcpServerEager", "setAgentMcpServerOff", "removeProjectMcpServer"].contains(&key)
}

/// An environment that keeps its rules in the newer place needs a change to the older one there too.
fn with_cleanup_rules(previous: &Value, patch: &Object) -> Value {
    let mut patch = patch.clone();
    let changed: Object = object(patch.get("storageCleanup").unwrap_or(&Value::Null)).into_iter().filter(|(key, _)| key.starts_with("worktree")).collect();
    if !changed.is_empty() && !previous["worktreeCleanup"].is_null() {
        let mut rules = project::worktree_cleanup(previous, None);
        rules.extend(changed);
        patch.insert("worktreeCleanup".into(), json!({ "mode": "custom", "rules": rules }));
    }
    patch.into()
}

/// Overrides hold whole values, so a partial patch is completed from the value in force.
fn override_entry(settings: &Value, project: &str, patch: &Object) -> Value {
    let effective = project::resolve(settings, Some(project), None).settings;
    let mut next = object(&settings["projectSettingsOverrides"][project]);
    for (key, value) in patch {
        let base = &effective[key];
        let entry = match (key.as_str(), value) {
            ("worktreeCleanup", Value::Object(cleanup)) if cleanup.get("mode").is_some_and(|mode| mode == "custom") => {
                let mut rules = project::worktree_cleanup(settings, Some(project));
                rules.extend(object(&value["rules"]));
                json!({ "mode": "custom", "rules": rules })
            }
            ("worktreeCleanup", Value::Object(_)) => json!({ "mode": "off" }),
            (key, Value::Null) if !contract().project_nullable.iter().any(|nullable| nullable == key) => {
                next.remove(key);
                continue;
            }
            // A new model must not inherit the previous model's options.
            (key, Value::Object(chosen)) if key.ends_with("ModelSelection") && base.is_object() && (chosen.contains_key("instanceId") || chosen.contains_key("model")) => {
                let mut entry = object(&json!({ "instanceId": base["instanceId"], "model": base["model"] }));
                entry.extend(chosen.clone());
                entry.into()
            }
            (_, Value::Object(value)) if base.is_object() => {
                let mut entry = object(base);
                entry.extend(value.clone());
                entry.into()
            }
            _ => value.clone(),
        };
        next.insert(key.clone(), entry);
    }
    next.into()
}

/// A row that edits some fields of an object setting resets only those.
fn clear_fields(settings: &Value, project: &str, keys: &[&str], fields: &[&str]) -> Value {
    let current = &settings["projectSettingsOverrides"][project];
    if fields.is_empty() || current.is_null() {
        return project::cleared(settings, project, keys);
    }
    let mut next = object(current);
    for key in keys {
        let inherited = &settings[*key];
        let kept = match (next.get(*key), inherited) {
            (Some(Value::Object(own)), Value::Object(whole)) if fields.iter().all(|field| whole.contains_key(*field)) => {
                let mut kept = own.clone();
                kept.extend(fields.iter().map(|field| (field.to_string(), whole[*field].clone())));
                Some(Value::from(kept)).filter(|kept| !same(kept, inherited))
            }
            _ => None,
        };
        match kept {
            Some(kept) => drop(next.insert(key.to_string(), kept)),
            None => drop(next.remove(*key)),
        }
    }
    if next.is_empty() { Value::Null } else { next.into() }
}

/// Projects that override these settings, as environment and project ids.
pub fn overriding(environments: &[&Environment], keys: &[&str], fields: &[&str]) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for environment in environments {
        let Some(settings) = &environment.settings else { continue };
        for (project, entry) in settings["projectSettingsOverrides"].as_object().into_iter().flatten() {
            let changes = |key: &&&str| entry.get(**key).is_some_and(|own| changes_fields(own, &settings[**key], fields));
            if keys.iter().filter(|key| contract().is_project(key)).any(|key| changes(&key)) {
                found.push((environment.id.clone(), project.clone()));
            }
        }
    }
    found
}

/// Settings the server left as they were: it is too old to know them, or too new.
pub fn dropped(write: &Write, saved: &Value) -> Vec<String> {
    let is_dropped = |key: &str, value: &Value| {
        if key == "backgroundActivity" {
            // Servers normalize this one, so only what is in force can be compared.
            let expected = background::resolve(&patch::apply(&write.previous, &json!({ key: value })));
            let (before, after) = (background::resolve(&write.previous), background::resolve(saved));
            return object(&before).iter().any(|(field, before)| expected[field] != *before && after[field] == *before);
        }
        !is_command(key) && was_dropped(value, &write.previous[key], &saved[key])
    };
    object(&write.patch).iter().filter(|(key, value)| is_dropped(key, value)).map(|(key, _)| key.clone()).collect()
}

fn was_dropped(value: &Value, before: &Value, saved: &Value) -> bool {
    match (value, before) {
        (Value::Null, _) => !before.is_null() && same(saved, before),
        (Value::Object(fields), _) if !before.is_array() && !saved.is_array() => fields.iter().any(|(key, next)| was_dropped(next, &before[key], &saved[key])),
        (Value::String(value), Value::String(held)) if value.trim() == held => false,
        _ => !same(value, before) && same(saved, before),
    }
}

/// The access a patch needs. Ports `requiredScopesForServerSettingsPatch`.
pub fn required_access(patch: &Value) -> Vec<&'static str> {
    let entries = object(patch);
    let overrides = object(&entries.get("projectSettingsOverrides").cloned().unwrap_or_default());
    let is_provider = |key: &str| ["providers", "providerInstances", "usageLimitSources", "textGenerators", "autoUpdateProviders", "mcpServers"].contains(&key);
    let has_own_server = overrides.values().any(|entry| object(&entry["mcpServers"]).values().any(|server| !server["transport"].is_null()));
    let providers = has_own_server || has_secret_reference(patch) || entries.keys().any(|key| is_provider(key) || key == "removeProjectMcpServer");
    let access = entries.contains_key("enablePreviewTunnel");
    let settings = entries.keys().any(|key| !is_provider(key) && key != "enablePreviewTunnel");
    let scripts = entries.contains_key("defaultProjectScripts") || overrides.values().any(|entry| entry.get("defaultProjectScripts").is_some());
    let mut needed = vec![];
    if settings || (!providers && !access) { needed.push("settings:write") }
    if providers { needed.push("providers:manage") }
    if access { needed.push("access:write") }
    if scripts { needed.push("orchestration:operate") }
    needed
}

fn has_secret_reference(value: &Value) -> bool {
    match value {
        Value::Object(fields) => is_secret_reference(value) || fields.values().any(has_secret_reference),
        Value::Array(items) => items.iter().any(has_secret_reference),
        _ => false,
    }
}

/// A credential named by where a secret manager keeps it. Only the server can follow one.
pub fn is_secret_reference(value: &Value) -> bool {
    let is_provider = |name: &str| (1..=64).contains(&name.len()) && !name.starts_with(['-', '_']) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let is_name = |name: &str| (1..=1024).contains(&name.len()) && !name.contains(['\r', '\n']);
    value["provider"].as_str().is_some_and(|name| is_provider(name.trim())) && value["reference"].as_str().is_some_and(|name| is_name(name.trim()))
}

/// Whether an administrator locked this setting, one around it, or one inside it.
pub fn is_locked(policy: &Value, path: &str) -> bool {
    let within = |inner: &str, outer: &str| inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('.'));
    policy["lockedSettings"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|locked| locked == path || within(locked, path) || within(path, locked))
}

const ECHOES: usize = 8;

/// The newest settings of one environment this client knows of. A save's answer may arrive before
/// the pushes of earlier saves, which must not look like someone else's change.
#[derive(Default)]
pub struct Newest {
    answer: Option<Answer>,
}

struct Answer {
    settings: Value,
    /// The pushed copy when the answer came.
    copy: Value,
    /// Answers whose push may still come.
    due: Vec<Value>,
}

impl Newest {
    /// What to plan the next save over.
    pub fn settings(&self, copy: &Value) -> Value {
        match &self.answer {
            Some(answer) if same(&answer.copy, copy) || answer.due.iter().any(|due| same(due, copy)) => answer.settings.clone(),
            _ => copy.clone(),
        }
    }

    /// `planned` is what the save was planned over, `copy` the pushed copy now.
    pub fn saved(&mut self, planned: &Value, before: &Value, copy: &Value, saved: Value) {
        let since = |due: &[Value], copy: &Value| due.iter().position(|held| same(held, copy)).map(|at| due[at + 1..].to_vec());
        let mut due = match self.answer.take() {
            Some(answer) if same(&answer.copy, before) => answer.due,
            Some(answer) => since(&answer.due, before).unwrap_or_default(),
            None => vec![],
        };
        due.push(saved.clone());
        let left = if same(copy, before) { Some(due.clone()) } else { since(&due, copy) };
        if left.is_none() && !same(copy, planned) {
            return;
        }
        let mut due = left.unwrap_or(due);
        due.drain(..due.len().saturating_sub(ECHOES));
        self.answer = Some(Answer { settings: saved, copy: copy.clone(), due });
    }
}
