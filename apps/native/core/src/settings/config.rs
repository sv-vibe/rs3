//! Keeps a server's configuration current from its event stream, as plain JSON. Covers the events
//! a client gets that asks for none of the compact forms. Ports `serverConfigProjection.ts`.
use serde_json::Value;

/// Asks for what the settings pages show: keybindings, published themes and usage sources too.
pub fn subscription() -> Value {
    serde_json::json!({ "environmentThemes": true, "usageLimitSources": true, "workspaceSnapshotsOnDemand": true })
}

/// Published themes and usage sources never come with a snapshot, only in events of their own.
const CARRIED: [&str; 2] = ["environmentThemes", "usageLimitSources"];

/// Returns whether anything changed.
pub fn apply(config: &mut Option<Value>, event: &Value) -> bool {
    let payload = &event["payload"];
    let part = match event["type"].as_str().unwrap_or_default() {
        "snapshot" => {
            let mut next = event["config"].clone();
            for key in CARRIED {
                if let Some(held) = config.as_ref().and_then(|config| config.get(key)) {
                    next[key] = held.clone();
                }
            }
            let is_new = config.as_ref() != Some(&next);
            *config = Some(next);
            return is_new;
        }
        "keybindingsUpdated" => vec![("keybindings", &payload["keybindings"]), ("issues", &payload["issues"])],
        "providerStatuses" => vec![("providers", &payload["providers"])],
        "settingsUpdated" => vec![("settings", &payload["settings"])],
        "environmentThemesUpdated" => vec![("environmentThemes", &payload["themes"])],
        "usageLimitSourcesUpdated" => vec![("usageLimitSources", &payload["sources"])],
        _ => return false,
    };
    let Some(config) = config else { return false };
    let mut is_new = false;
    for (key, value) in part {
        if config[key] != *value {
            config[key] = value.clone();
            is_new = true;
        }
    }
    is_new
}
