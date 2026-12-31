//! Compares this composer with the web's own: `web/parsed.json` and `web/keys.json` are what the
//! TypeScript composer made of the same text and the same keys.
use super::{doc::*, draft::*, inline::*};
use core::prelude::v1::test;
use serde_json::Value;

fn utf16(text: &str, at: usize) -> usize {
    text[..at].encode_utf16().count()
}

fn bytes(text: &str, units: usize) -> usize {
    let mut left = units;
    text.char_indices().find(|(_, c)| {
        let done = left == 0;
        left = left.saturating_sub(c.len_utf16());
        done
    }).map_or(text.len(), |(at, _)| at)
}

fn shown(draft: &Draft) -> String {
    draft.blocks.iter().map(|block| if block.is_rule() { "---" } else { &block.inline.text }).collect::<Vec<_>>().join("\n")
}

fn step(draft: &mut Draft, step: &Value, sent: &mut Vec<String>) {
    draft.now += 5;
    if let Some(text) = step["type"].as_str() {
        text.chars().for_each(|c| draft.type_text(c.encode_utf8(&mut [0; 4])));
    } else if let Some(text) = step["paste"].as_str() {
        draft.paste(text);
    } else if let Some(text) = step["preedit"].as_str() {
        if text.is_empty() { draft.commit("") } else { draft.compose(text) }
    } else if let Some(text) = step["commit"].as_str() {
        draft.commit(text);
    } else if let Some(ms) = step["wait"].as_u64() {
        draft.now += ms;
    } else if let Some(at) = step["at"].as_u64() {
        let to = step["to"].as_u64().unwrap_or(at);
        for _ in 0..2 {
            let written = write(&draft.blocks);
            let place = |at: u64| written.position(bytes(&written.value, at as usize));
            draft.select(Selection { anchor: place(at), head: place(to) });
        }
    } else if let Some(key) = step["key"].as_str() {
        press(draft, key, sent);
    }
}

fn press(draft: &mut Draft, key: &str, sent: &mut Vec<String>) {
    let at = draft.selection.head;
    let text = draft.blocks[at.block].inline.text.clone();
    let to = |draft: &mut Draft, head: Pos, extend: bool| {
        let next = Selection { anchor: if extend { draft.selection.anchor } else { head }, head };
        if next != draft.selection {
            draft.select(next);
        }
    };
    let last = draft.blocks.len() - 1;
    let above = |draft: &Draft| if at.block == 0 { at } else { Pos { block: at.block - 1, at: draft.blocks[at.block - 1].inline.len() } };
    let below = if at.block == last { at } else { Pos { block: at.block + 1, at: 0 } };
    match key {
        "enter" => {
            if let Entered::Send = draft.enter(false) {
                sent.push(trimmed(&draft.value()).to_owned());
            }
        }
        "shift-enter" => drop(draft.enter(true)),
        "tab" => drop(draft.tab(false)),
        "shift-tab" => drop(draft.tab(true)),
        "backspace" => draft.backspace(None),
        "delete" => draft.delete(None),
        "ctrl-backspace" => draft.backspace(Some(Pos { at: previous_word(&text, at.at), ..at })),
        "ctrl-delete" => draft.delete(Some(Pos { at: next_word(&text, at.at), ..at })),
        "ctrl-a" => draft.select_all(),
        "ctrl-b" => draft.toggle(BOLD),
        "ctrl-i" => draft.toggle(ITALIC),
        "ctrl-e" => draft.toggle(CODE),
        "ctrl-shift-s" => draft.toggle(STRIKE),
        "ctrl-z" => drop(draft.undo()),
        "ctrl-y" | "ctrl-shift-z" => drop(draft.redo()),
        "home" | "shift-home" => to(draft, Pos { at: 0, ..at }, key.contains("shift")),
        "end" | "shift-end" => to(draft, Pos { at: text.len(), ..at }, key.contains("shift")),
        "left" if !draft.selection.is_empty() => { let start = draft.selection.start(); to(draft, start, false) }
        "right" if !draft.selection.is_empty() => { let end = draft.selection.end(); to(draft, end, false) }
        "left" if draft.cross_edge(false) => {}
        "right" if draft.cross_edge(true) => {}
        "left" | "shift-left" => { let next = if at.at == 0 { above(draft) } else { Pos { at: previous_grapheme(&text, at.at), ..at } }; to(draft, next, key.contains("shift")) }
        "right" | "shift-right" => { let next = if at.at == text.len() { below } else { Pos { at: next_grapheme(&text, at.at), ..at } }; to(draft, next, key.contains("shift")) }
        "ctrl-left" => { let next = if at.at == 0 { above(draft) } else { Pos { at: previous_word(&text, at.at), ..at } }; to(draft, next, false) }
        "ctrl-right" => { let next = if at.at == text.len() { below } else { Pos { at: next_word(&text, at.at), ..at } }; to(draft, next, false) }
        "ctrl-end" => { let end = draft.end(); to(draft, end, false) }
        _ => {}
    }
}

fn load(kept: &str, name: &str) -> Vec<Value> {
    let text = std::env::var("WEB").map_or(kept.to_owned(), |folder| std::fs::read_to_string(format!("{folder}/{name}")).unwrap());
    serde_json::from_str(&text).unwrap()
}

#[test]
fn reads_and_writes_what_the_web_does() {
    let mut wrong = 0;
    let cases = load(include_str!("web/parsed.json"), "parsed.json");
    for case in &cases {
        let value = case["value"].as_str().unwrap();
        let blocks = open(value);
        let mut found: Vec<Value> = vec![];
        let mut above: Vec<&str> = vec![];
        for block in &blocks {
            let name = match &block.kind {
                Kind::Paragraph => "paragraph".into(),
                Kind::Heading { level, .. } => format!("heading{level}"),
                Kind::Quote { .. } => "blockquote/paragraph".into(),
                Kind::Code { language, .. } => format!("codeBlock{language}"),
                Kind::Rule { .. } => "rule".into(),
                Kind::Item(item) => {
                    above.truncate(item.depth);
                    above.push(if item.is_task() { "taskList/taskItem/" } else if item.number().is_some() { "orderedList/listItem/" } else { "bulletList/listItem/" });
                    format!("{}paragraph", above.concat())
                }
            };
            let spans = block.inline.spans().map(|(range, run)| {
                let names: Vec<_> = [(BOLD, "bold"), (CODE, "code"), (ITALIC, "italic"), (STRIKE, "strike")].iter().filter(|(mark, _)| run.marks & mark != 0).map(|(_, name)| *name).collect();
                let text = run.chip.as_ref().map_or(block.inline.text[range].to_owned(), |chip| format!("<{}>", chip.source));
                serde_json::json!([text, names.join(" ")])
            });
            found.push(serde_json::json!([name, spans.collect::<Vec<_>>()]));
        }
        let written = write(&blocks).value;
        if found != *case["blocks"].as_array().unwrap() || written != case["serialized"] || trimmed(&written) != case["sent"] {
            wrong += 1;
            println!("## {value:?}\n  web  {}\n       {}\n  here {}\n       {written:?}", serde_json::to_string(&case["blocks"]).unwrap(), case["serialized"], serde_json::to_string(&found).unwrap());
        }
    }
    assert_eq!(wrong, 0, "of {}", cases.len());
}

#[test]
fn keys_do_what_they_do_on_the_web() {
    let cases = load(include_str!("web/keys.json"), "keys.json");
    let mut wrong = 0;
    for case in &cases {
        let mut draft = Draft::new(case["value"].as_str().unwrap());
        draft.now = 10_000;
        let (mut sent, mut before) = (vec![], String::new());
        // After an undo the web keeps the source it hides in its text, so what is shown cannot be compared.
        let mut undone = false;
        for (index, state) in case["states"].as_array().unwrap().iter().enumerate() {
            let action = index.checked_sub(1).map(|index| &case["steps"][index]);
            if let Some(action) = action {
                undone |= matches!(action["key"].as_str(), Some("ctrl-z" | "ctrl-y" | "ctrl-shift-z"));
                step(&mut draft, action, &mut sent);
            }
            let written = write(&draft.blocks);
            let place = |at: Pos| utf16(&written.value, written.offset(at));
            let here = serde_json::json!({ "value": written.value, "anchor": place(draft.selection.anchor), "head": place(draft.selection.head), "shown": shown(&draft) });
            let copied = draft.copied();
            let same = ["value", "anchor", "head", "shown"].iter().all(|key| *key == "shown" && undone || here[key] == state[key]) && state["copied"].as_str().unwrap_or("") == copied;
            // Joining a line onto a quote leaves the web's caret after the text it brought.
            if !same && here["value"] == state["value"] && here["shown"] == state["shown"] && action.is_some_and(|action| action["key"] == "backspace") && matches!(draft.blocks[draft.selection.head.block].kind, Kind::Quote { .. }) {
                break;
            }
            // The cases come from Linux, where Ctrl+Right stops before the spaces that it passes on Windows.
            if !same && cfg!(windows) && here["value"] == state["value"] && action.is_some_and(|action| action["key"] == "ctrl-right") {
                let at = |state: &Value| bytes(&written.value, state["head"].as_u64().unwrap() as usize);
                if written.value.get(at(state)..at(&here)).is_some_and(|passed| !passed.is_empty() && passed.trim().is_empty()) {
                    break;
                }
            }
            if !same {
                wrong += 1;
                println!("## {} | {}\n  before {before}\n  {}\n  web    {state}\n  here   {here} copied {copied:?}", case["name"], case["value"], action.unwrap_or(&Value::Null));
                break;
            }
            before = state.to_string();
        }
        let web: Vec<_> = case["sent"].as_array().unwrap().iter().map(|text| text.as_str().unwrap()).collect();
        if sent != web {
            println!("## {} sent {sent:?}, the web {web:?}", case["name"]);
            wrong += 1;
        }
    }
    assert_eq!(wrong, 0, "of {}", cases.len());
}
