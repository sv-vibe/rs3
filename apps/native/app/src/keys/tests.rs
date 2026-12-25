//! Compares the rules with the web's own on generated input: see `web.mjs`.
use super::{press::*, rules::*};
use core::prelude::v1::test;
use serde_json::Value;

fn compile(rules: &Value) -> Vec<Rule> {
    serde_json::from_value::<Vec<Written>>(rules.clone()).unwrap().iter().filter_map(Written::compile).collect()
}

fn texts(value: &Value) -> Vec<&str> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

/// `RS3_WEB_CASES` names a folder with more cases than the few kept here.
fn cases() -> Vec<Value> {
    let kept = include_str!("cases.json").to_owned();
    let text = std::env::var("RS3_WEB_CASES").map_or(kept, |folder| std::fs::read_to_string(format!("{folder}/keys/cases.json")).unwrap());
    serde_json::from_str(&text).unwrap()
}

#[test]
fn rules_answer_as_in_the_web_app() {
    let mut wrong = 0;
    for case in cases() {
        let (custom, active) = (with_defaults(compile(&case["custom"])), with_defaults(compile(&case["active"])));
        let mac = case["platform"] == "MacIntel";
        let context = texts(&case["context"]);
        let facts = |name: &str| context.contains(&name) || name == "isDesktop" || name == "isMac" && mac;
        let handled = case["handled"].is_array().then(|| texts(&case["handled"]));
        let handles = |command: &str| handled.as_ref().is_none_or(|starts| starts.iter().any(|start| command.starts_with(start)));
        let event = &case["event"];
        let text = |key: &str| event[key].as_str().unwrap_or_default().to_owned();
        let press = Press { key: text("key"), code: text("code"), meta: event["metaKey"] == true, ctrl: event["ctrlKey"] == true, shift: event["shiftKey"] == true, alt: event["altKey"] == true, altgr: event["altGraph"] == true };
        let asked = Asked { press: &press, mac, facts: &facts, handles: &handles };
        let named = case["named"].as_str().unwrap();
        let label = |facts: &dyn Fn(&str) -> bool| shortcuts(&custom, named, mac, facts).first().map(|shortcut| shortcut.parts(mac).join(if mac { "" } else { "+" }));
        let parsed: Vec<bool> = serde_json::from_value::<Vec<Written>>(case["custom"].clone()).unwrap().iter().map(|rule| rule.compile().is_some()).collect();
        let here = |name: &str| name == "isDesktop" || name == "isMac" && mac;
        let place = place(&custom, named, mac, &here);
        let ours = serde_json::json!([parsed, asked.command(&custom), asked.command_or_script(&custom, &active), label(&facts), label(&|name| place.contains(&name) || here(name))]);
        let theirs = serde_json::json!([case["parsed"], case["command"], case["chat"], case["label"], case["where"]]);
        if ours != theirs {
            wrong += 1;
            println!("{case}\nours   {ours}\ntheirs {theirs}\n");
        }
    }
    assert_eq!(wrong, 0);
}
