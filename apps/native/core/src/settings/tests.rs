use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use super::{
    background, keys, patch, project, same,
    scope::{self, Checkout, Choice, Group, Kind, Known},
    scoped::{self, Change, Environment, Newest, Plan},
    search,
};

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn list(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

fn groups() -> Vec<Group> {
    let checkout = |environment: &str, project: &str, root: &str| Checkout { environment: environment.into(), project: project.into(), root: root.into() };
    let group = |key: &str, name: &str, checkouts| Group { key: key.into(), name: name.into(), checkouts, is_archived: false };
    vec![group("app", "App", vec![checkout("e1", "p1", "/a"), checkout("e1", "p2", "/b"), checkout("e2", "p1", "/a")]), group("solo", "Solo", vec![checkout("e3", "p1", "/s")])]
}

fn resolve(choice: &Value) -> scope::Scope {
    let known = |id: &str| Known { id: id.into(), label: id.to_uppercase(), address: String::new() };
    let choice = Choice { project: text(&choice["project"]), environment: text(&choice["machine"]), checkout: text(&choice["checkout"]) };
    scope::resolve(&choice, &groups(), &["e1", "e2", "e3"].map(known))
}

fn answer(kind: &str, input: &Value) -> Value {
    let settings = &input["settings"];
    let environments: Vec<Environment> = list(&input["environments"])
        .iter()
        .map(|item| Environment {
            id: text(&item["id"]).unwrap(),
            label: text(&item["label"]).unwrap(),
            is_connected: item["connected"] == true,
            version: None,
            settings: Some(item["settings"].clone()).filter(|settings| !settings.is_null()),
        })
        .collect();
    let key = text(&input["key"]).unwrap_or_default();
    let fields: Vec<&'static str> = list(&input["fields"]).iter().map(|field| &*text(field).unwrap().leak()).collect();
    let planned = |change: Change| {
        let Plan { client, writes, refused } = scoped::plan(&resolve(&input["choice"]), &environments, &change, input["isDevicePage"] == true);
        json!({ "client": client, "writes": writes.iter().map(|write| json!({ "environment": write.environment, "patch": write.patch })).collect::<Vec<_>>(), "refused": refused })
    };
    let is_mac = input["mac"] == true;
    let rows = || keys::rows(&list(&input["bindings"]), is_mac);
    match kind {
        "apply" => {
            let mut next = patch::apply(settings, &input["patch"]);
            next["backgroundActivity"] = background::normalize(&next);
            for key in ["projectAutoPullOverrides", "projectScriptOverrides", "automaticGitFetchInterval", "providerHealthRefreshInterval", "backgroundActivityProfile"] {
                next.as_object_mut().unwrap().remove(key);
            }
            next
        }
        "access" => {
            let mut needed = scoped::required_access(&input["patch"]);
            needed.sort_unstable();
            json!(needed)
        }
        "background" => background::normalize(settings),
        "project" => {
            let resolved = project::resolve(settings, input["project"].as_str(), Some(&input["file"]).filter(|file| !file.is_null()));
            let named = |key: &String| match resolved.source(key) {
                project::Source::Environment => "environment",
                project::Source::Project => "project",
                project::Source::File => "rs3.json",
            };
            json!({ "settings": resolved.settings, "sources": super::contract().project.iter().map(|key| (key.clone(), named(key))).collect::<BTreeMap<_, _>>() })
        }
        "scope" => match resolve(&input["choice"]) {
            scope::Scope { kind: Err(why), .. } => json!({ "unavailable": why }),
            scope::Scope { kind: Ok(kind), label, checkouts, environments } => {
                let kind = match kind {
                    Kind::All => "all",
                    Kind::Environment => "environment",
                    Kind::Project => "project",
                    Kind::Checkout => "checkout",
                };
                json!({ "kind": kind, "label": label, "environments": environments, "checkouts": checkouts.iter().map(Checkout::key).collect::<Vec<_>>() })
            }
        },
        "plan" => planned(Change::Set(input["change"].clone())),
        "clear" => planned(Change::Clear { keys: vec![key.leak()], fields }),
        "overriding" => json!(scoped::overriding(&environments.iter().collect::<Vec<_>>(), &[&key], &fields)),
        "shown" => {
            let targets = scoped::targets(&resolve(&input["choice"]), &environments, &HashMap::new());
            let source = match scoped::source(&targets, &[&key]) {
                None => "mixed",
                Some(project::Source::Environment) => "environment",
                Some(project::Source::Project) => "project",
                Some(project::Source::File) => "rs3.json",
            };
            json!({ "mixed": scoped::is_mixed(&targets, &[&key], &[]), "source": source })
        }
        "shortcut" => {
            let written = input["text"].as_str().unwrap();
            keys::parse(written).map_or(Value::Null, |shortcut| json!({ "input": keys::input(&shortcut), "shortcut": shortcut, "mac": keys::caps(written, true), "other": keys::caps(written, false) }))
        }
        "when" => match keys::parse_when(input["text"].as_str().unwrap()) {
            Ok(node) if !node.is_null() => json!({ "text": keys::when(&node), "unknown": keys::unknown_names(&node), "node": node }),
            _ => Value::Null,
        },
        "rows" => rows().iter().map(|row| json!({ "command": row.command, "key": row.key, "when": row.when, "source": format!("{:?}", row.source), "unassigned": row.is_unassigned, "conflicts": row.conflicts, "defaultKey": row.default_key, "defaultWhen": row.default_when, "bound": row.is_bound })).collect(),
        "filter" => json!(rows().iter().enumerate().filter(|(_, row)| keys::matches(row, input["query"].as_str().unwrap(), is_mac)).map(|(index, _)| index).collect::<Vec<_>>()),
        "groups" => json!(keys::groups(&rows())),
        "pairing QR" => {
            let code = super::qr::pairing(input["url"].as_str().unwrap()).unwrap();
            json!(code.iter().map(|row| row.as_slice()).collect::<Vec<_>>())
        }
        "search" => {
            let entries = list(&input["entries"]);
            let entry = |item: &Value| {
                let terms = list(&item["terms"]).iter().filter_map(text).collect::<Vec<_>>().join("\n").leak();
                search::Entry { title: text(&item["title"]).unwrap().leak(), page: text(&item["page"]).unwrap().leak(), terms, is_secondary: item["secondary"] == true }
            };
            json!(search::search(input["query"].as_str().unwrap(), &entries.iter().map(entry).collect::<Vec<_>>()))
        }
        _ => panic!("unknown kind {kind}"),
    }
}

/// Run by core/gen/check.sh.
#[test]
#[ignore = "needs the product repo"]
fn matches_the_web_app() {
    let cases: Vec<Value> = serde_json::from_slice(&std::fs::read(std::env::var("RS3_SETTINGS_CASES").unwrap()).unwrap()).unwrap();
    let mut counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for case in &cases {
        let kind = case["kind"].as_str().unwrap();
        let answer = answer(kind, &case["input"]);
        let count = counts.entry(kind.into()).or_default();
        count.0 += 1;
        if same(&answer, &case["expected"]) {
            continue;
        }
        count.1 += 1;
        if count.1 <= 2 {
            let mut differences = vec![];
            differ("", &answer, &case["expected"], &mut differences);
            differences.truncate(6);
            let mut input = case["input"].clone();
            ["settings", "environments", "bindings", "entries"].iter().for_each(|key| drop(input.as_object_mut().unwrap().remove(*key)));
            println!("{kind} {input}\n  {}", differences.join("\n  "));
        }
    }
    println!("kind: cases, wrong: {counts:#?}");
    assert!(counts.values().all(|(_, wrong)| *wrong == 0));
}

fn differ(path: &str, ours: &Value, theirs: &Value, found: &mut Vec<String>) {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => a.keys().chain(b.keys().filter(|key| !a.contains_key(*key))).for_each(|key| differ(&format!("{path}.{key}"), &ours[key], &theirs[key], found)),
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a.iter().zip(b).enumerate().for_each(|(at, (a, b))| differ(&format!("{path}[{at}]"), a, b, found)),
        _ if same(ours, theirs) => {}
        _ => found.push(format!("{path}: ours {ours}, web {theirs}")),
    }
}

#[test]
fn shortcut_labels_accept_multibyte_key_names() {
    assert_eq!(keys::caps("ctrl+ёж", false), ["Ctrl", "Ёж"]);
}

#[test]
fn an_answer_that_overtakes_its_push_is_not_undone_by_it() {
    let at = |step: i64| json!({ "step": step });
    let mut newest = Newest::default();
    newest.saved(&at(0), &at(0), &at(0), at(1));
    newest.saved(&at(1), &at(0), &at(0), at(2));
    assert_eq!(newest.settings(&at(0)), at(2));
    assert_eq!(newest.settings(&at(1)), at(2), "the late push of the first save");
    assert_eq!(newest.settings(&at(9)), at(9), "someone else's change");
}
