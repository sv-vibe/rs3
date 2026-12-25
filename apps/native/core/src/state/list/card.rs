//! Stored sidebar row tokens, as in threadRowLayout.ts.
use serde_json::{Value, json};

pub const LINES: [&str; 4] = ["top", "middle", "bottom", "hidden"];
const DEFAULT: [&[&str]; 4] = [
    &["projectIcon", "projectName", "spacer", "time"],
    &["title:truncate"],
    &["environment:wide", "spacer", "terminals", "subagents", "pullRequest", "issues", "agents"],
    &["branch:wide"],
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub lines: [Vec<&'static str>; 4],
    pub keep: bool,
}

pub fn id(item: &str) -> &str {
    item.split(':').next().unwrap_or_default()
}

impl Card {
    pub fn read(stored: &Value) -> Self {
        let custom = LINES.iter().any(|line| stored[line].as_array().is_some_and(|tokens| !tokens.is_empty()));
        let mut lines: [Vec<&'static str>; 4] = Default::default();
        for (index, line) in LINES.iter().enumerate() {
            for item in stored[line].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if id(item) == "spacer" && index != 3 {
                    lines[index].push("spacer");
                } else if let Some(&known) = DEFAULT.iter().flat_map(|line| line.iter()).find(|token| id(token) == id(item) && id(item) != "spacer")
                    && !lines.iter().flatten().any(|token| id(token) == id(item))
                {
                    let token = match (id(item), item.split(':').nth(1)) {
                        ("branch", Some("compact")) => "branch:compact",
                        ("environment", Some("compact")) => "environment:compact",
                        ("title", Some("wrap")) => "title:wrap",
                        _ => known,
                    };
                    let at = if index == 3 && id(item) == "title" { 1 } else { index };
                    lines[at].push(token);
                }
            }
        }
        for (index, defaults) in DEFAULT.iter().enumerate() {
            for &item in *defaults {
                if !custom || item != "spacer" && !lines.iter().flatten().any(|token| id(token) == id(item)) {
                    lines[index].push(item);
                }
            }
        }
        let keep = custom && stored["keep"].as_array().into_iter().flatten().any(|line| line == "bottom" || line == "middle");
        Self { lines, keep }
    }

    pub fn stored(&self) -> Value {
        if *self == Self::read(&Value::Null) { return json!({}); }
        let [top, middle, bottom, hidden] = &self.lines;
        let keep: &[&str] = if self.keep { &["middle", "bottom"] } else { &[] };
        json!({ "top": top, "middle": middle, "bottom": bottom, "hidden": hidden, "keep": keep })
    }

    pub fn move_item(&mut self, from: usize, index: usize, to: usize, at: usize) {
        let item = self.lines[from][index];
        if to == 3 && id(item) == "title" { return; }
        self.lines[from].remove(index);
        if to != 3 || item != "spacer" {
            let at = at.min(self.lines[to].len());
            self.lines[to].insert(at, item);
        }
    }

    pub fn folder(&self) -> [Vec<&'static str>; 2] {
        let mut lines: [Vec<_>; 2] = Default::default();
        for line in &self.lines[..3] {
            let at = usize::from(!line.iter().any(|item| id(item) == "title"));
            for &token in line {
                if matches!(id(token), "projectIcon" | "projectName" | "title" | "time") { continue; }
                if at == 1 && token == "spacer" && lines[at].last().is_none_or(|last| *last == "spacer") { continue; }
                lines[at].push(token);
            }
        }
        if lines[1].last() == Some(&"spacer") { lines[1].pop(); }
        lines
    }
}
