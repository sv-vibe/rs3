//! Compares the search with the web's own on generated input: see `keys/web.mjs`.
use super::{paths, rows::*};
use rs3_core::search::*;
use core::prelude::v1::test;
use gpui_kit::assets::IconName;
use serde_json::{Value, json};
use std::{collections::HashMap, rc::Rc};

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// JavaScript counts places in UTF-16 units.
fn units(text: &str, at: usize) -> usize {
    text.chars().take(at).map(char::len_utf16).sum()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn subject(value: &Value) -> Subject {
    let some = |key: &str| value[key].as_str().map(str::to_owned);
    Subject {
        id: text(&value["id"]),
        title: text(&value["title"]),
        branch: some("branch"),
        project: some("projectTitle"),
        environment: some("environmentLabel"),
        pull_requests: list(&value["pullRequests"]).iter().map(|item| PullRequest { number: item["number"].as_i64().unwrap(), title: item["title"].as_str().map(str::to_owned), references: list(&item["references"]).iter().map(text).collect() }).collect(),
        issues: list(&value["issues"]).iter().map(|item| Issue { key: text(&item["displayKey"]), title: text(&item["title"]), scope: text(&item["scope"]), url: text(&item["url"]) }).collect(),
        activity_at: value["activityAt"].as_f64(),
        opens: value["opens"].is_object().then(|| Opens {
            opened_at: value["opens"]["openedAt"].as_f64().unwrap(),
            scored_at: None,
            score: value["opens"]["score"].as_f64().unwrap(),
            picks: list(&value["opens"]["picks"]).iter().map(|pick| Pick { query: text(&pick["query"]), at: pick["at"].as_f64().unwrap() }).collect(),
        }),
        untouched: value["untouchedAutomated"] == true,
        settled: value["settled"] == true,
        pinned: value["pinned"] == true,
        ..Default::default()
    }
}

fn items(value: &Value) -> Vec<Item> {
    let item = |value: &Value| {
        let words: Vec<String> = list(&value["words"]).iter().map(text).collect();
        let words: Vec<&str> = words.iter().map(String::as_str).filter(|word| *word != value["title"]).collect();
        let act = if value["choices"].is_array() { Act::Menu(Rc::new(vec![Group::new("choices", "Choices", items(&value["choices"]))])) } else { Act::Run(Rc::new(|_, _| {})) };
        Item { is_secondary: value["secondary"] == true, thread: value["thread"].is_object().then(|| Rc::new(subject(&value["thread"]))), ..Item::new(text(&value["value"]), text(&value["title"]), IconName::Search, &words, act) }
    };
    list(value).iter().map(item).collect()
}

/// `RS3_WEB_CASES` names a folder with more cases than the few kept here.
fn cases(kept: &str, name: &str) -> Vec<Value> {
    let text = std::env::var("RS3_WEB_CASES").map_or(kept.to_owned(), |folder| std::fs::read_to_string(format!("{folder}/palette/{name}")).unwrap());
    serde_json::from_str(&text).unwrap()
}

#[test]
fn searches_find_what_the_web_app_finds() {
    let mut wrong = 0;
    for case in cases(include_str!("cases.json"), "cases.json") {
        let (typed, now) = (text(&case["query"]), case["now"].as_f64().unwrap());
        let (actions, threads) = (items(&case["actions"]), items(&case["threads"]));
        let root = [Group::new("actions", "Actions", actions), Group::new("recent-threads", "Recent Threads", threads.iter().take(2).cloned().collect())];
        let subjects: HashMap<String, &Subject> = threads.iter().map(|item| (item.value.to_string(), item.thread.as_deref().unwrap())).collect();
        let matches = list(&case["matches"]).iter().map(|found| Message { thread: text(&found["thread"]), by_user: found["source"] == "user", quality: found["quality"].as_f64().unwrap(), hits: found["hits"].as_f64().unwrap(), written_at: text(&found["messageCreatedAt"]), ..Default::default() }).collect();
        let query = typed.strip_prefix('>').unwrap_or(&typed);
        let ranked = rank_messages(matches, &subjects, query, now);
        let messages: Vec<Item> = ranked.iter().map(|message| Item { message: Some(Rc::new(message.clone())), ..threads.iter().find(|thread| thread.value == message.thread).unwrap().clone() }).collect();
        let (projects, settings) = (items(&case["projects"]), items(&case["settings"]));
        let in_menu = case["in_menu"] == true;
        let menu = root[0].items.iter().find_map(|item| if let Act::Menu(groups) = &item.act { Some(groups.clone()) } else { None });
        let shown = if in_menu { menu.as_ref().unwrap().as_slice() } else { &root };
        let all = Everything { root: &root, threads: &threads, projects: &projects, settings: &settings, messages: &messages, messages_for: query.trim(), lead: case["lead"].as_str(), now };
        let hint = |item: &Item| item.hint.as_ref().map(|hint| format!("{}: {} {}", hint.label, hint.text, hint.ranges.iter().map(|range| format!("{}-{}", units(&hint.text, range.start), units(&hint.text, range.end))).collect::<Vec<_>>().join(" "))).unwrap_or_default();
        let found: Vec<Value> = find(shown, &typed, in_menu, &all).iter().map(|group| json!([group.label, group.items.iter().map(|item| json!([item.value, item.title, hint(item)])).collect::<Vec<_>>()])).collect();
        let ours = json!([ranked.iter().map(|message| &message.thread).collect::<Vec<_>>(), found]);
        let theirs = json!([case["ranked"], case["found"]]);
        // JavaScript takes half an emoji for a letter.
        if ours != theirs && typed.chars().all(|c| c.len_utf16() == 1) {
            wrong += 1;
            println!("query {typed:?} in menu {in_menu}\nours   {ours}\ntheirs {theirs}\n");
        }
    }
    assert_eq!(wrong, 0);
}

#[test]
fn folders_and_clones_are_named_as_in_the_web_app() {
    let mut wrong = 0;
    for case in cases(include_str!("paths.json"), "paths.json") {
        let get = |key: &str| text(&case[key]);
        let (typed, start, own, windows) = (get("text"), get("start"), get("own"), case["windows"] == true);
        let entries: Vec<(String, String)> = list(&case["entries"]).iter().map(|name| (text(name), format!("/x/{}", text(name)))).collect();
        let named = |(found, exact): (Vec<&(String, String)>, Option<&(String, String)>)| json!([found.iter().map(|entry| &entry.0).collect::<Vec<_>>(), exact.map(|entry| &entry.0)]);
        let is_path = paths::is_path(&typed, windows);
        let browsed = paths::browsed(&typed, windows);
        let checks = [
            ("is_path", json!(is_path)),
            ("browsed", json!(is_path.then_some(&browsed))),
            ("up", json!(is_path && paths::ends_in_separator(&browsed.0) && paths::parent(&browsed.0).is_some())),
            ("parent", json!(paths::parent(&typed))),
            ("below", json!(paths::below(&typed, &own))),
            ("resolved", json!(paths::resolve(&typed, case["cwd"].as_str(), windows))),
            ("title", json!(paths::title(&typed))),
            ("begin", json!(paths::start(&typed))),
            ("same", json!(paths::same_folder(&typed, &get("other")))),
            ("matching", named(paths::matching(&entries, &start))),
            ("pinned", named(paths::matching_destination(&entries, &start, &own, windows))),
            ("complete", paths::complete(&paths::matching(&entries, &start).0, &start).map_or(Value::Null, |(name, whole)| json!({ "name": name, "isComplete": whole }))),
            ("clone_url", json!(paths::clone_url(&get("url")))),
            ("clone_name", json!(paths::clone_name(&get("url")))),
            ("clone_tree", json!(paths::clone_tree(&get("url")).unwrap_or_else(|| paths::clone_name(&get("url"))))),
            ("clone_folder", json!(paths::clone_folder(&typed, &own))),
            ("destination", json!(paths::destination_in(&typed, &get("chosen"), &own, windows))),
            ("slug", json!(paths::slug(&get("name")))),
        ];
        for (name, ours) in checks.iter().filter(|(name, ours)| *ours != case[*name]) {
            wrong += 1;
            println!("{name} ours {ours} theirs {} text {typed:?} cwd {} url {:?} start {start:?} own {own:?} chosen {:?} windows {windows} entries {}", case[*name], case["cwd"], get("url"), get("chosen"), case["entries"]);
        }
    }
    assert_eq!(wrong, 0);
}
