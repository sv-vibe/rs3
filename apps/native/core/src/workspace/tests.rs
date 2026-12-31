//! `RS3_WORKSPACE_CASES=<file> cargo test -p rs3-core workspace` compares the ports with the
//! product's TypeScript on the cases of `conformance/workspace.mjs`.
use super::{branches::*, git, paths, relations, repositories, scripts};
use rs3_wire::generated::OrchestrationV2Subagent as Subagent;
use serde_json::{Value, json};

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn read<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value}"))
}

fn mode(value: &Value) -> Mode {
    if value == "worktree" { Mode::Worktree } else { Mode::Local }
}

fn mode_name(mode: Mode) -> Value {
    json!(if mode == Mode::Worktree { "worktree" } else { "local" })
}

fn run(name: &str, a: &[Value]) -> Value {
    let status = |value: &Value| (!value.is_null()).then(|| read(value));
    match name {
        "menu" => git::menu(status(&a[0]).as_ref(), a[1] == true).into_iter().map(|entry| json!([entry.label, entry.disabled])).collect(),
        "quick" => {
            let (label, quick) = git::quick(status(&a[0]).as_ref(), a[1] == true);
            match quick {
                git::Quick::Run(action) => json!([label, "run_action", action]),
                git::Quick::Pull => json!([label, "run_pull", null]),
                git::Quick::Publish => json!([label, "open_publish", null]),
                git::Quick::Hint(hint) => json!([label, "show_hint", hint]),
                git::Quick::HintText(hint) => json!([label, "show_hint", hint]),
            }
        }
        "confirm" => {
            let copy = git::default_branch_copy(&read(&a[0]), text(&a[1]), a[2] == true, git::term(status(&a[3]).as_ref()));
            json!([copy.title, copy.description, copy.proceed])
        }
        "refusal" => json!(git::feature_branch_refusal(&read(&a[0]), text(&a[1]), a[2] == true)),
        "live" => json!(git::live_branch(a[0].as_str(), &read(&a[1]))),
        "totals" => {
            let totals = git::totals(&read(&a[0]));
            json!([totals.insertions, totals.deletions, totals.base])
        }
        "apply" => a.iter().fold(json!(null), |current, event| json!(git::apply(status(&current), read(event)))),
        "temporary" => json!(is_temporary(text(&a[0]))),
        "sanitize" => json!(sanitize(text(&a[0]))),
        "local" => json!(local_name(text(&a[0]), a[1].as_str())),
        "locked" => json!(locked_label(a[0].as_str(), mode(&a[1]))),
        "effective" => mode_name(effective_mode(a[0].as_str(), a[1] == true, mode(&a[2]), a[3] == true)),
        "after" => mode_name(mode_after_branch(a[0].as_str(), a[1].as_str(), mode(&a[2]))),
        "trigger" => json!(trigger_label(a[0].as_str(), mode(&a[1]), a[2].as_str(), a[3].as_bool(), a[4] == true)),
        "target" => {
            let target = selection_target(text(&a[0]), a[1].as_str(), a[2].as_str(), a[3].as_str(), a[4] == true);
            json!([target.checkout, target.worktree, target.reuses, target.stays])
        }
        "shortcut" => json!(scripts::shortcut(&read(&a[0]))),
        "imports" => json!(scripts::imports(text(&a[0]), &read::<Vec<_>>(&a[1]))),
        "script-id" => json!(scripts::next_id(text(&a[0]), &read::<Vec<String>>(&a[1]))),
        "scripts" => json!(scripts::resolve(&a[0], text(&a[1]), &read::<Vec<_>>(&a[2]))),
        "typed" => json!(scripts::typed(text(&a[0]))),
        "dispatch" => json!(paths::dispatchable(text(&a[0]), a[1].as_str(), a[2] == true)),
        "title" => json!(paths::title(text(&a[0]))),
        "parent" => json!(paths::parent(text(&a[0]))),
        "browse" => json!([paths::folder_of(text(&a[0])), paths::leaf(text(&a[0])), paths::enter(text(&a[0]), "next"), paths::initial_query(text(&a[0])), paths::comparable(text(&a[0]))]),
        "clone-name" => json!(paths::clone_name(text(&a[0]))),
        "destination" => json!(paths::clone_destination(text(&a[0]), text(&a[1]))),
        "select" => {
            let choices: Option<Vec<repositories::Repository>> = read(&a[0]);
            let chosen: Option<Vec<String>> = read(&a[1]);
            let selection = repositories::select(choices.as_deref(), chosen.as_deref());
            json!([selection.selected, selection.label, selection.needs_choice, selection.sent])
        }
        "sections" => {
            let changed = repositories::changed(&read::<Vec<_>>(&a[0]), &read::<Vec<_>>(&a[1]));
            let task = (!a[4].is_null()).then(|| read(&a[4]));
            let sections = repositories::sections(&changed, &read::<Vec<_>>(&a[2]), a[3].as_str(), task.as_ref(), a[5] == true);
            sections.into_iter().map(|section| json!([section.key, section.name, section.cwd, format!("{:?}", section.origin).to_lowercase()])).collect()
        }
        "relations" => {
            let shells: Vec<_> = read(&a[0]);
            let (thread, subagents, transfers): (_, Vec<_>, Vec<_>) = (read(&a[1]), read(&a[2]), read(&a[3]));
            let edges = relations::edges(&shells, Some(relations::Open { thread: &thread, subagents: &subagents, transfers: &transfers }));
            let target = relations::merge_target(&thread);
            relations::around(&thread.id, &shells, &edges, target.as_deref()).into_iter().map(|row| json!([row.thread, format!("{:?}", row.edge.kind).to_lowercase(), row.is_parent, row.status])).collect()
        }
        "remoteTasks" => {
            let standing = |agent: &Subagent| agent.remote_child.as_ref().and_then(|child| relations::standing(agent.status.as_str(), child)).map(|standing| format!("{standing:?}").to_lowercase());
            relations::one_per_remote_thread(&read::<Vec<_>>(&a[0])).into_iter().map(|agent| json!([agent.id, standing(agent)])).collect()
        }
        "agentTitle" => json!(relations::agent_title(text(&a[0]))),
        "lacksWorktree" => json!(relations::lacks_worktree(a[0].as_str().map(str::to_owned).as_ref(), &read::<Vec<_>>(&a[1]))),
        _ => panic!("no port named {name}"),
    }
}

#[test]
fn matches_the_original() {
    let Ok(path) = std::env::var("RS3_WORKSPACE_CASES") else { return };
    let (mut count, mut wrong) = (0, vec![]);
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let found = run(text(&case["name"]), case["args"].as_array().unwrap());
        count += 1;
        if found != case["expect"] {
            wrong.push(format!("{line}\n  found {found}"));
        }
    }
    assert!(count > 0 && wrong.is_empty(), "{} of {count} differ:\n{}", wrong.len(), wrong.iter().take(12).map(String::as_str).collect::<Vec<_>>().join("\n"));
}
