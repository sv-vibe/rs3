//! Background activity: a profile, or one with changes. Ports `backgroundActivitySettings.ts`.
use serde_json::{Value, json};

use super::{Object, contract, object};

const DEFAULT_PROFILE: &str = "balanced";
const FIELDS: [&str; 8] = [
    "automaticGitFetchInterval", "providerHealthRefreshInterval", "hostPowerMonitorActiveInterval", "hostPowerMonitorIdleInterval",
    "pauseWhenHostLocked", "pauseWhenHostLowPower", "pauseWhenClientLowPower", "pauseWhenOnBattery",
];

fn preset(profile: &str) -> &'static Value {
    let presets = &contract().background_activity;
    presets.get(profile).unwrap_or(&presets[DEFAULT_PROFILE])
}

fn base(activity: &Value) -> &str {
    let named = if activity["profile"] == "custom" { &activity["baseProfile"] } else { &activity["profile"] };
    named.as_str().unwrap_or(DEFAULT_PROFILE)
}

fn resolve_activity(activity: &Value) -> Value {
    let mut resolved = object(preset(base(activity)));
    if activity["profile"] == "custom" {
        for (key, value) in activity["overrides"].as_object().into_iter().flatten().filter(|(_, value)| !value.is_null()) {
            resolved.insert(key.clone(), value.clone());
        }
    }
    resolved.insert("profile".into(), base(activity).into());
    resolved.into()
}

/// The profile and every interval in force, whether they come from it or from changes, old or new.
pub fn resolve(settings: &Value) -> Value {
    let activity = &settings["backgroundActivity"];
    let is_default = activity["profile"].as_str().is_none_or(|profile| profile == DEFAULT_PROFILE)
        && activity["baseProfile"].is_null()
        && activity["overrides"].as_object().is_none_or(Object::is_empty);
    let old = |key: &str| settings.get(key).unwrap_or(contract().default(key));
    let old_keys = ["automaticGitFetchInterval", "providerHealthRefreshInterval"];
    let has_old = ["backgroundActivityProfile", old_keys[0], old_keys[1]].iter().any(|key| old(key) != contract().default(key));
    if !(is_default && has_old) {
        return resolve_activity(activity);
    }
    let profile = old("backgroundActivityProfile").as_str().unwrap_or(DEFAULT_PROFILE);
    let changed: Object = old_keys.iter().filter(|key| old(key) != &preset(profile)[**key]).map(|key| (key.to_string(), old(key).clone())).collect();
    resolve_activity(&json!({ "profile": "custom", "baseProfile": profile, "overrides": changed }))
}

/// Only what differs from the profile.
pub fn normalize(settings: &Value) -> Value {
    let resolved = resolve(settings);
    let profile = resolved["profile"].as_str().unwrap_or(DEFAULT_PROFILE);
    let changed: Object = FIELDS.iter().filter(|key| resolved[**key] != preset(profile)[**key]).map(|key| (key.to_string(), resolved[*key].clone())).collect();
    if changed.is_empty() {
        return json!({ "schemaVersion": 1, "profile": profile, "overrides": {} });
    }
    json!({ "schemaVersion": 1, "profile": "custom", "baseProfile": profile, "overrides": changed })
}

/// `balanced`, `performance`, `battery-saver` or `advanced`.
pub fn option(settings: &Value) -> String {
    match normalize(settings)["profile"].as_str() {
        Some("custom") | None => "advanced".into(),
        Some(profile) => profile.into(),
    }
}

/// The patch that picks a profile as it is.
pub fn pick(profile: &str) -> Value {
    json!({ "backgroundActivity": { "schemaVersion": 1, "profile": profile, "overrides": {} } })
}

/// The patch that changes the profile under the custom intervals.
pub fn share(settings: &Value, profile: &str) -> Value {
    let normalized = normalize(settings);
    let changed = if normalized["profile"] == "custom" { normalized["overrides"].clone() } else { json!({}) };
    json!({ "backgroundActivity": { "schemaVersion": 1, "profile": "custom", "baseProfile": profile, "overrides": changed } })
}

/// The patch that changes one interval or rule.
pub fn change(settings: &Value, key: &str, value: Value) -> Value {
    let resolved = resolve(settings);
    let mut changed: Object = FIELDS.iter().map(|key| (key.to_string(), resolved[*key].clone())).collect();
    changed.insert(key.into(), value);
    json!({ "backgroundActivity": { "schemaVersion": 1, "profile": "custom", "baseProfile": base(&settings["backgroundActivity"]), "overrides": changed } })
}
