//! Checks the cases `terminal.mjs` prints against the Rust terminal logic.
#[path = "../../../core/src/terminal/mod.rs"]
#[allow(unused)]
mod terminal;

use serde_json::{Value, json};
use std::{collections::BTreeMap, io::BufRead};
use terminal::{input, layout::{Layout, Split, default_name, next_id}, links::{self, Host, Kind}, replay};

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().map(|item| text(item).to_owned()).collect()
}

fn links(line: &str) -> Value {
    let found = links::find(line).into_iter().map(|link| json!({"kind": if link.kind == Kind::Url { "url" } else { "path" }, "text": link.text, "start": link.start, "end": link.end}));
    found.collect::<Vec<_>>().into()
}

/// None where the client refuses what the original allows: a path on another machine.
fn resolve(input: &Value) -> Option<Value> {
    let host = Host { name: "box".into(), home: text(&input[2]).into() };
    let target = links::resolve(text(&input[0]), text(&input[1]), &host)?;
    let mut out = target.path;
    if let Some(line) = target.line {
        out += &format!(":{line}");
        out += &target.column.map(|column| format!(":{column}")).unwrap_or_default();
    }
    Some(out.into())
}

/// The states after each step, as the web app stores them.
fn layout(steps: &Value) -> Value {
    let mut threads = terminal::layout::Thread::default();
    let states = steps.as_array().into_iter().flatten().map(|step| {
        let id = text(&step[1]);
        match text(&step[0]) {
            "add" => threads.place(id, Layout::add),
            "split" => threads.place(id, |layout, id| layout.split(id, if step[2] == "vertical" { Split::Vertical } else { Split::Horizontal })),
            "open" => threads.set_open(step[1] == true),
            "activate" => threads.layout.activate(id),
            "close" => threads.close(id),
            "ensure" => threads.show(id),
            "height" => threads.layout.set_height(step[1].as_f64().unwrap_or(0.) as f32),
            _ => threads.list(&list(&step[1]), Some(text(&step[2]))),
        }
        if threads.layout == Layout::default() {
            return Value::Null;
        }
        let mut state = json!(threads.layout);
        for group in state["terminalGroups"].as_array_mut().into_iter().flatten() {
            if group["splitDirection"] == "horizontal" {
                group.as_object_mut().map(|group| group.remove("splitDirection"));
            }
        }
        state["terminalHeight"] = json!(threads.layout.height as i64);
        state
    });
    states.collect::<Vec<_>>().into()
}

fn main() {
    let (mut counts, mut wrong) = (BTreeMap::<String, usize>::new(), 0);
    for line in std::io::stdin().lock().lines() {
        let case: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let (kind, input, expect) = (text(&case["kind"]), &case["input"], &case["expect"]);
        let actual = match kind {
            "links" => links(text(input)),
            "resolve" => match resolve(input) {
                None if text(expect).starts_with("//") || text(expect).starts_with("\\\\") => continue,
                actual => actual.unwrap_or_default(),
            },
            "skip" => {
                let (state, data) = replay::skip_continuation(input[0].as_u64().unwrap() as u32, text(&input[1]));
                json!({"state": state, "data": data})
            }
            "pieces" => input::pieces(text(input)).into(),
            "label" => default_name(text(input)).into(),
            "next" => next_id(list(input).iter().map(String::as_str), None).into(),
            _ => layout(input),
        };
        *counts.entry(kind.into()).or_default() += 1;
        if actual != *expect {
            wrong += 1;
            if wrong <= 20 {
                println!("{kind} {input}\n  expected {expect}\n  actual   {actual}");
            }
        }
    }
    println!("{counts:?}, {wrong} wrong");
    std::process::exit(i32::from(wrong > 0));
}
