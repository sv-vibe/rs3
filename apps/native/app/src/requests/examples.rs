//! Made up requests, written as the server sends them.
use crate::requests::{Choices, Requests, Selection, wire};
use rs3_wire::generated::{ManagedPolicySummary, OrchestrationV2RuntimeRequest, OrchestrationV2TurnItem, RuntimeMode, ServerProvider};
use serde_json::{Value, from_value, json};

pub const THREAD: &str = "thread-1";

fn request(id: &str, kind: &str, capability: Value) -> Value {
    json!({
        "id": id, "nodeId": "node-1", "providerTurnId": null, "nativeRequestRef": null, "kind": kind, "status": "pending",
        "responseCapability": capability, "createdAt": "2026-12-24T12:00:00.000Z", "resolvedAt": null,
    })
}

fn item(id: &str, kind: &str, fields: Value) -> Value {
    let mut item = json!({
        "id": id, "threadId": THREAD, "runId": "run-1", "nodeId": null, "providerThreadId": null, "providerTurnId": null,
        "nativeItemRef": null, "parentItemId": null, "ordinal": 1, "status": "waiting", "title": null, "startedAt": null,
        "completedAt": null, "updatedAt": "2026-12-24T12:00:00.000Z", "type": kind,
    });
    item.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    item
}

fn live() -> Value {
    json!({ "type": "live", "providerSessionId": "session-1" })
}

fn approval(id: &str, kind: &str, fields: Value) -> (Value, Value) {
    let mut fields = fields;
    fields["requestId"] = id.into();
    fields["requestKind"] = kind.into();
    (request(id, kind, live()), item(&format!("item-{id}"), "approval_request", fields))
}

fn questions(id: &str, questions: Value) -> (Value, Value) {
    (request(id, "user_input", live()), item(&format!("item-{id}"), "user_input_request", json!({ "requestId": id, "questions": questions })))
}

/// Any other name gives none.
pub fn requests(scene: &str) -> Requests {
    let mut asked: Vec<(Value, Value)> = Vec::new();
    let mut other: Vec<Value> = Vec::new();
    let mut subagent = false;
    match scene {
        "approval" => {
            let (mut request, item) = approval("command-1", "command", json!({
                "prompt": "rm -rf build && npm run deploy -- --target staging\u{202e}gnigats", "reason": "The build folder holds files of the last release.",
                "fullAccessOverride": "ask_rule",
                "options": [
                    { "decision": "decline", "label": "Decline" },
                    { "decision": "acceptForSession", "label": "Allow for workspace", "warning": "Allows \"npm run *\" in this workspace until the server restarts." },
                    { "decision": "acceptAlways", "label": "Always allow", "scope": "project" },
                    { "decision": "cancel", "label": "Cancel" },
                    { "decision": "accept", "label": "Approve" },
                ],
            }));
            request["responseCapability"]["supportsFeedback"] = true.into();
            asked.push((request, item));
        }
        "hooks" => asked.push(approval("hooks-1", "command", json!({
            "prompt": "Run this repository's push hooks?",
            "pushHooks": { "branch": "feat/pickers", "files": [".husky/pre-push"], "commands": [{ "name": "lint", "command": "npm run lint" }] },
            "options": [{ "decision": "decline", "label": "Don't push" }, { "decision": "accept", "label": "Run hooks and push" }],
        }))),
        "long" => asked.push(approval("long-1", "file-change", json!({
            "prompt": format!("{}rm -rf /", (0..4000).map(|line| format!("line {line} of a very long change\n")).collect::<String>()), "appName": "Editor",
        }))),
        "subagent" => {
            subagent = true;
            asked.push(approval("child-1", "file-read", json!({ "prompt": "/etc/hosts" })));
        }
        "gone" => {
            let (mut request, item) = approval("gone-1", "permission", json!({ "prompt": "Use the network" }));
            request["responseCapability"] = json!({ "type": "not_resumable", "reason": "The server restarted." });
            asked.push((request, item));
        }
        "question" => asked.push(questions("question-1", json!([{
            "id": "database", "header": "Database", "question": "Which **database** should the service use? See `docs/storage.md`.",
            "options": [
                { "label": "PostgreSQL", "description": "Already runs in production.", "preview": "```sh\ndocker compose up postgres\n```" },
                { "label": "SQLite", "description": "One file, no server.", "value": "sqlite" },
                { "label": "Decide later", "description": "Decide later" },
            ],
        }]))),
        "several" => asked.push(questions("several-1", json!([
            { "id": "style", "header": "Style", "question": "Tabs or spaces?", "options": [{ "label": "Tabs", "description": "One per level" }, { "label": "Spaces", "description": "Four per level" }] },
            { "id": "checks", "header": "Checks", "question": "Which checks must pass before a merge?", "multiSelect": true, "minSelections": 2, "required": true, "options": [
                { "label": "Lint", "description": "Lint" }, { "label": "Types", "description": "Types" }, { "label": "Tests", "description": "The whole suite" },
            ] },
            { "id": "name", "header": "Name", "question": "What should the package be called?", "options": [], "initialAnswer": "rs3-tools" },
        ]))),
        "secret" => other.push(item("secret-1", "secret_request", json!({
            "label": "GITLAB_TOKEN", "reason": "Needed to read the private registry. Create one at https://gitlab.example.com/-/user_settings/personal_access_tokens.",
            "placeholder": "glpat-…", "secretStatus": "pending",
        }))),
        "fields" => other.push(item("fields-1", "secret_request", json!({
            "label": "Staging sign-in", "reason": "The end to end tests sign in to staging.", "url": "https://staging.example.com\\@example.org/login", "delivery": "file", "secretStatus": "pending",
            "fields": [
                { "name": "email", "label": "Email", "secret": false, "placeholder": "you@example.com" },
                { "name": "password", "label": "Password" },
                { "name": "otp", "label": "One-time code", "optional": true },
            ],
        }))),
        "unknown" => asked.push((request("unknown-1", "browser_sign_in", live()), json!({ "type": "browser_sign_in" }))),
        "all" => {
            return ["approval", "secret", "question"].map(requests).into_iter().fold(requests("none"), |all, next| Requests {
                approvals: [all.approvals, next.approvals].concat(),
                questions: [all.questions, next.questions].concat(),
                secrets: [all.secrets, next.secrets].concat(),
                ..all
            });
        }
        _ => {}
    }
    let (asked, items): (Vec<Value>, Vec<Value>) = asked.into_iter().unzip();
    let asked: Vec<OrchestrationV2RuntimeRequest> = asked.into_iter().map(|value| from_value(value).unwrap()).collect();
    let items: Vec<OrchestrationV2TurnItem> = items.into_iter().chain(other).map(|value| from_value(value).unwrap()).collect();
    let pending = wire::pending(THREAD, &asked, items.iter());
    let mut requests = if subagent { Requests::default() } else { pending.clone() };
    if subagent {
        requests.add_subagent("Check the hosts file", pending);
    }
    requests.can_answer = true;
    requests.can_remember = true;
    requests
}

pub fn providers() -> Vec<ServerProvider> {
    let effort = |id: &str, role: Value| json!({ "type": "select", "id": id, "label": "Reasoning", "role": role, "options": [
        { "id": "rs3:default", "label": "Default", "isDefault": true }, { "id": "low", "label": "Low" }, { "id": "high", "label": "High", "description": "Slower, for hard problems." },
    ] });
    let agent = json!({ "type": "select", "id": "agent", "label": "Agent", "options": [{ "id": "build", "label": "Build", "isDefault": true }, { "id": "plan", "label": "Plan" }, { "id": "review", "label": "Review" }] });
    let mut models = vec![
        json!({ "slug": "claude/opus-5", "name": "Claude Opus 5", "subProvider": "Anthropic", "isCustom": false, "badge": "new", "capabilities": { "optionProfileId": "p0" } }),
        json!({ "slug": "claude/haiku", "name": "Claude Haiku", "subProvider": "Anthropic", "isCustom": false, "capabilities": { "optionDescriptors": [{ "type": "boolean", "id": "fastMode", "label": "Fast mode", "currentValue": true }] } }),
        json!({ "slug": "local/qwen", "name": "Qwen Coder", "isCustom": true }),
        json!({ "slug": "old/one", "name": "Older model", "isCustom": false, "isLegacy": true }),
    ];
    models.extend((1..=300).map(|at| json!({ "slug": format!("gate/m{at}"), "name": format!("Gateway model {at}"), "subProvider": "Gateway", "isCustom": false, "capabilities": { "optionDescriptors": [effort("variant", Value::Null), agent] } })));
    let provider = json!({
        "instanceId": "main", "driver": "example", "displayName": "Main", "enabled": true, "installed": true, "version": null, "status": "ready",
        "auth": { "status": "authenticated" }, "checkedAt": "2026-12-24T12:00:00.000Z", "models": models, "slashCommands": [], "skills": [],
        "subProviders": [{ "name": "Anthropic" }, { "name": "Gateway" }, { "name": "Offline", "unavailableReason": "Not signed in" }],
        "supportedRuntimeModes": ["approval-required", "auto-accept-edits", "auto", "full-access"],
    });
    vec![from_value(provider).unwrap()]
}

pub fn choices(selection: Selection, mode: RuntimeMode) -> Choices {
    let effort = json!({ "p0": [{ "type": "select", "id": "effort", "label": "Reasoning", "options": [
        { "id": "low", "label": "Low" }, { "id": "medium", "label": "Medium", "isDefault": true }, { "id": "high", "label": "High", "description": "Slower, for hard problems." },
    ] }, { "type": "boolean", "id": "fastMode", "label": "Fast mode", "currentValue": true }] });
    let policy: ManagedPolicySummary = from_value(json!({ "organization": "Example Ltd", "lockedSettings": [], "limits": { "maxRuntimeMode": "auto" } })).unwrap();
    let mut choices = wire::choices(&providers(), Some(&from_value(effort).unwrap()), Some(&policy), selection, None, mode, false, true);
    choices.favorites.insert(("main".into(), "local/qwen".into()));
    choices
}
