//! `apps/web/src/projectScripts.ts` and `packages/shared/src/projectScripts.ts`.
use rs3_wire::generated::ProjectScript as Script;
use serde_json::{Map, Value, json};

const LONGEST_ID: usize = 24;

/// `resolveProjectScripts`: which list of scripts a project uses.
pub fn resolve(settings: &Value, project: &str, own: &[Script]) -> Vec<Script> {
    let read = |list: &Value| serde_json::from_value::<Vec<Script>>(list.clone()).ok();
    let shared = || read(&settings["defaultProjectScripts"]).unwrap_or_default();
    if let Some(scripts) = read(&settings["projectSettingsOverrides"][project]["defaultProjectScripts"]) {
        return scripts;
    }
    if settings["projectSettingsFolded"] == true {
        return shared();
    }
    match settings["projectScriptOverrides"].get(project) {
        Some(Value::Null) => shared(),
        Some(legacy) => read(legacy).unwrap_or_default(),
        None if !own.is_empty() => own.to_vec(),
        None => shared(),
    }
}

/// The settings change that saves a project's scripts.
pub fn patch(settings: &Value, project: &str, scripts: &[Script], has_overrides: bool) -> Value {
    if !has_overrides {
        return json!({ "projectScriptOverrides": { project: scripts } });
    }
    let mut entry = settings["projectSettingsOverrides"][project].as_object().cloned().unwrap_or_else(Map::new);
    entry.insert("defaultProjectScripts".into(), json!(scripts));
    json!({ "projectSettingsOverrides": { project: entry } })
}

/// `nextProjectScriptId`.
pub fn next_id(name: &str, taken: &[String]) -> String {
    let words = |text: &str| text.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).collect::<Vec<_>>().join("-");
    let mut base = words(name.trim());
    base.truncate(LONGEST_ID);
    let base = match base.trim_end_matches('-') {
        "" => "script".to_owned(),
        base => base.to_owned(),
    };
    let numbered = (2..).map(|suffix: u32| {
        let suffix = format!("-{suffix}");
        let room = (LONGEST_ID - suffix.len()).max(1).min(base.len());
        format!("{}{suffix}", if base.len() + suffix.len() <= LONGEST_ID { &base } else { &base[..room] })
    });
    std::iter::once(base.clone()).chain(numbered).find(|id| !taken.contains(id)).unwrap_or(base)
}

/// `primaryProjectScript`: the one its button runs.
pub fn primary(scripts: &[Script]) -> Option<&Script> {
    let settles = |script: &&Script| script.run_on_settle == Some(true);
    scripts.iter().find(|script| !script.run_on_worktree_create && !settles(script)).or_else(|| scripts.iter().find(|script| !settles(script)))
}

/// `releaseClaimedRoles`: only one script runs on worktree creation, and one on settling.
pub fn release(script: &mut Script, saved: &Script) {
    if saved.run_on_worktree_create {
        script.run_on_worktree_create = false;
    }
    if saved.run_on_settle == Some(true) && script.run_on_settle == Some(true) {
        script.run_on_settle = Some(false);
    }
}

/// `projectScriptTerminalInput`: the leading space keeps it out of most shells' history.
pub fn typed(command: &str) -> String {
    format!(" {}\r", command.replace("\r\n", "\r").replace('\n', "\r"))
}

/// Only unconditional shortcuts are editable from the action's form.
pub fn shortcut(key: &rs3_wire::generated::KeybindingShortcut) -> String {
    let mut parts = Vec::new();
    for (held, name) in [(key.mod_key, "mod"), (key.ctrl_key, "ctrl"), (key.meta_key, "meta"), (key.alt_key, "alt"), (key.shift_key, "shift")] {
        if held {
            parts.push(name);
        }
    }
    parts.push(match key.key.as_str() {
        " " => "space",
        "escape" => "esc",
        key => key,
    });
    parts.join("+")
}

/// ProjectScriptsControl offers the file's actions that have neither a name nor a command in use.
pub fn imports(contents: &str, current: &[Script]) -> Option<Vec<Script>> {
    let file: Value = serde_json::from_str(contents).ok()?;
    let Some(entries) = file.get("scripts") else { return Some(vec![]) };
    let entries = entries.as_array().filter(|entries| entries.len() <= 50)?;
    let mut scripts = vec![];
    for entry in entries {
        let mut entry = entry.as_object()?.clone();
        entry.insert("id".into(), json!(""));
        entry.entry("icon").or_insert(json!("play"));
        entry.entry("runOnWorktreeCreate").or_insert(json!(false));
        let mut script: Script = serde_json::from_value(Value::Object(entry)).ok()?;
        script.name = script.name.trim().to_owned();
        script.command = script.command.trim().to_owned();
        if script.name.is_empty() || script.command.is_empty() || !matches!(script.icon.as_str(), "play" | "test" | "lint" | "configure" | "build" | "debug") {
            return None;
        }
        if !current.iter().any(|other| other.command == script.command || other.name.to_lowercase() == script.name.to_lowercase()) {
            scripts.push(script);
        }
    }
    Some(scripts)
}
