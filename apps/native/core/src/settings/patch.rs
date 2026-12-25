//! What a saved change makes of the settings, to show it before the server says so.
//! Ports `applyServerSettingsPatch`.
use serde_json::{Value, json};

use super::{Object, background, object, project::CLEANUP_RULES};

pub fn merge(current: &Value, patch: &Value) -> Value {
    let (Value::Object(current), Value::Object(patch)) = (current, patch) else { return patch.clone() };
    let mut next = current.clone();
    for (key, value) in patch {
        let merged = match next.get(key) {
            Some(existing) if existing.is_object() && value.is_object() => merge(existing, value),
            _ => value.clone(),
        };
        next.insert(key.clone(), merged);
    }
    next.into()
}

/// These replace each entry whole, and null removes one.
const ENTRIES: [&str; 4] = ["usageLimitSources", "textGenerators", "usageModelAliases", "mcpServers"];
const WHOLE: [&str; 9] = ["sourceControlWriterModelSelection", "reviewGuideModelSelection", "disabledSkills", "defaultSidebarRowLayout", "providerInstances", "defaultModelSelection", "fallbackModelSelection", "defaultProjectScripts", "providerModelPreferences"];

fn toggled(names: &Value, name: &Value, is_in: bool) -> Value {
    let mut names = names.as_array().cloned().unwrap_or_default();
    if names.contains(name) != is_in {
        if is_in { names.push(name.clone()) } else { names.retain(|held| held != name) }
    }
    names.into()
}

pub fn apply(current: &Value, patch: &Value) -> Value {
    let mut plain = object(patch);
    let mut next = current.clone();
    let taken = |plain: &mut Object, key: &str| plain.remove(key);
    let mut replaced: Vec<(String, Value)> = Vec::new();
    for key in WHOLE {
        if let Some(value) = taken(&mut plain, key) {
            replaced.push((key.into(), value));
        }
    }
    for key in ENTRIES {
        let Some(changes) = taken(&mut plain, key) else { continue };
        let mut entries = object(&current[key]);
        for (id, entry) in object(&changes) {
            match entry {
                Value::Null => drop(entries.remove(&id)),
                entry if key == "textGenerators" && entry.get("update").is_some() => {
                    if entries.contains_key(&id) {
                        entries.insert(id, entry["update"].clone());
                    }
                }
                entry => drop(entries.insert(id, entry)),
            }
        }
        replaced.push((key.into(), entries.into()));
    }
    if let Some(changes) = taken(&mut plain, "projectSettingsOverrides") {
        let mut entries = object(&current["projectSettingsOverrides"]);
        for (project, entry) in object(&changes) {
            let kept = entries.get(&project).map(|held| held["providerInstances"].clone()).filter(|held| !held.is_null());
            let mut entry = object(&entry);
            if let Some(kept) = kept.filter(|_| !entry.is_empty() && !entry.contains_key("providerInstances")) {
                entry.insert("providerInstances".into(), kept);
            }
            if entry.is_empty() { drop(entries.remove(&project)) } else { drop(entries.insert(project, entry.into())) }
        }
        replaced.push(("projectSettingsOverrides".into(), entries.into()));
    }
    if let Some(hosts) = taken(&mut plain, "sourceControlHosts") {
        let mut entries = object(&current["sourceControlHosts"]);
        for (kind, fields) in object(&hosts) {
            let mut held = entries.get(&kind).map(object).unwrap_or_default();
            held.extend(object(&fields));
            entries.insert(kind, held.into());
        }
        replaced.push(("sourceControlHosts".into(), entries.into()));
    }
    for (key, list, flag) in [("setAgentMcpServerOff", "disabledAgentMcpServers", "off"), ("setMcpServerEager", "eagerMcpServers", "eager")] {
        if let Some(change) = taken(&mut plain, key) {
            replaced.push((list.into(), toggled(&current[list], &change["name"], change[flag] == true)));
        }
    }
    if let Some(changes) = taken(&mut plain, "setModelFavorites") {
        let mut favorites = current["favorites"].clone();
        for change in changes.as_array().into_iter().flatten() {
            let named = json!({ "provider": change["provider"], "model": change["model"] });
            favorites = toggled(&favorites, &named, change["favorite"] == true);
        }
        replaced.push(("favorites".into(), favorites));
    }
    let mut preferences = object(&current["providerModelPreferences"]);
    let (hidden, order) = (taken(&mut plain, "setModelsHidden"), taken(&mut plain, "setProviderModelOrder"));
    if hidden.is_some() || order.is_some() {
        let blank = || json!({ "hiddenModels": [], "modelOrder": [] });
        for change in hidden.iter().flat_map(|changes| changes.as_array()).flatten() {
            let held = preferences.entry(change["provider"].as_str().unwrap_or_default()).or_insert_with(blank);
            held["hiddenModels"] = toggled(&held["hiddenModels"], &change["model"], change["hidden"] == true);
        }
        if let Some(order) = order {
            preferences.entry(order["provider"].as_str().unwrap_or_default()).or_insert_with(blank)["modelOrder"] = order["modelOrder"].clone();
        }
        replaced.push(("providerModelPreferences".into(), preferences.into()));
    }
    let (cleanup, activity) = (taken(&mut plain, "worktreeCleanup"), taken(&mut plain, "backgroundActivity"));
    if let Some(changes) = activity {
        let mut merged = merge(&background::normalize(current), &changes);
        if !changes["overrides"].is_null() {
            merged["overrides"] = changes["overrides"].clone();
        }
        replaced.push(("backgroundActivity".into(), merged));
    }
    if let Some(chosen) = taken(&mut plain, "textGenerationModelSelection") {
        // A new model must not inherit the previous model's options.
        let mut selection = object(&current["textGenerationModelSelection"]);
        if !chosen["instanceId"].is_null() || !chosen["model"].is_null() {
            selection.remove("options");
        }
        selection.extend(object(&chosen));
        replaced.push(("textGenerationModelSelection".into(), selection.into()));
    }
    let removed_server = taken(&mut plain, "removeProjectMcpServer");
    next = merge(&next, &plain.into());
    if let Some(cleanup) = cleanup {
        let mut cleanup = cleanup;
        if cleanup["mode"] == "custom" {
            let mut rules: Object = CLEANUP_RULES.iter().map(|rule| (rule.to_string(), next["storageCleanup"][*rule].clone())).collect();
            if current["worktreeCleanup"]["mode"] == "custom" {
                rules.extend(object(&current["worktreeCleanup"]["rules"]));
            }
            rules.extend(object(&cleanup["rules"]));
            cleanup["rules"] = rules.into();
        }
        replaced.push(("worktreeCleanup".into(), cleanup));
    }
    for (key, value) in replaced {
        next[key] = value;
    }
    if patch.get("backgroundActivity").is_some() {
        let own = json!({ "backgroundActivity": next["backgroundActivity"] });
        let resolved = background::resolve(&own);
        next["backgroundActivity"] = background::normalize(&own);
        next["backgroundActivityProfile"] = resolved["profile"].clone();
        for key in ["automaticGitFetchInterval", "providerHealthRefreshInterval"] {
            next[key] = resolved[key].clone();
        }
    }
    if let Some(removed) = removed_server
        && let Some(servers) = next["projectSettingsOverrides"][removed["projectId"].as_str().unwrap_or_default()]["mcpServers"].as_object_mut()
    {
        servers.remove(removed["name"].as_str().unwrap_or_default());
    }
    next
}
