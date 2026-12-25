//! The keybinding list and what its editor accepts. Ports `KeybindingsSettings.logic.ts` and the
//! parser in `packages/shared/src/keybindings.ts`.
use serde_json::{Value, json};

use super::contract;

const MODIFIERS: [(&str, &str); 5] = [("modKey", "mod"), ("metaKey", "meta"), ("ctrlKey", "ctrl"), ("altKey", "alt"), ("shiftKey", "shift")];
const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub command: String,
    /// As in keybindings.json. Empty for a command without a shortcut.
    pub key: String,
    pub when: String,
    pub source: Source,
    pub is_unassigned: bool,
    pub default_key: Option<String>,
    pub default_when: String,
    pub is_bound: bool,
    /// Names of commands that take the same keys.
    pub conflicts: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    Default,
    Custom,
    Project,
}

/// Writes a shortcut as keybindings.json has it, such as `mod+shift+k`.
pub fn input(shortcut: &Value) -> String {
    let mut parts: Vec<&str> = MODIFIERS.iter().filter(|(field, _)| shortcut[*field] == true).map(|(_, name)| *name).collect();
    parts.push(match shortcut["key"].as_str().unwrap_or_default() {
        " " => "space",
        "escape" => "esc",
        key => key,
    });
    parts.join("+")
}

/// Reads one. None if it is not a shortcut.
pub fn parse(text: &str) -> Option<Value> {
    let text = text.to_lowercase();
    let mut tokens: Vec<&str> = text.split('+').map(str::trim).collect();
    let trailing = tokens.iter().rev().take_while(|token| token.is_empty()).count();
    tokens.truncate(tokens.len() - trailing);
    match trailing {
        0 => {}
        2 => tokens.push("+"),
        _ => return None,
    }
    let mut key = None;
    let mut shortcut = json!({ "key": "", "metaKey": false, "ctrlKey": false, "shiftKey": false, "altKey": false, "modKey": false });
    for token in tokens {
        let modifier = match token {
            "" => return None,
            "cmd" | "meta" => "metaKey",
            "ctrl" | "control" => "ctrlKey",
            "shift" => "shiftKey",
            "alt" | "option" => "altKey",
            "mod" => "modKey",
            _ if key.is_some() || token.contains(char::is_whitespace) => return None,
            _ => {
                key = Some(match token {
                    "space" => " ",
                    "esc" => "escape",
                    token => token,
                });
                continue;
            }
        };
        shortcut[modifier] = true.into();
    }
    shortcut["key"] = key?.into();
    Some(shortcut)
}

/// Writes a condition. An `and` or `or` inside another condition gets parentheses.
pub fn when(node: &Value) -> String {
    let wrap = |node: &Value| if node["type"] == "and" || node["type"] == "or" { format!("({})", when(node)) } else { when(node) };
    match node["type"].as_str() {
        Some("identifier") => node["name"].as_str().unwrap_or_default().into(),
        Some("not") => format!("!{}", wrap(&node["node"])),
        Some("and") => format!("{} && {}", wrap(&node["left"]), wrap(&node["right"])),
        Some("or") => format!("{} || {}", wrap(&node["left"]), wrap(&node["right"])),
        _ => String::new(),
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Name(String),
    Not,
    And,
    Or,
    Open,
    Close,
}

fn tokens(text: &str) -> Option<Vec<Token>> {
    let mut found = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let (token, length) = match first {
            '&' if rest.starts_with("&&") => (Token::And, 2),
            '|' if rest.starts_with("||") => (Token::Or, 2),
            '!' => (Token::Not, 1),
            '(' => (Token::Open, 1),
            ')' => (Token::Close, 1),
            c if c.is_ascii_alphabetic() || c == '_' => {
                let length = rest.find(|c: char| !(c.is_ascii_alphanumeric() || "_.-".contains(c))).unwrap_or(rest.len());
                (Token::Name(rest[..length].into()), length)
            }
            _ => return None,
        };
        found.push(token);
        rest = rest[length..].trim_start();
    }
    Some(found)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn takes(&mut self, token: Token) -> bool {
        let is_next = self.tokens.get(self.at) == Some(&token);
        self.at += usize::from(is_next);
        is_next
    }

    fn either(&mut self, depth: usize) -> Option<Value> {
        let mut left = self.both(depth)?;
        while self.takes(Token::Or) {
            left = json!({ "type": "or", "left": left, "right": self.both(depth)? });
        }
        Some(left)
    }

    fn both(&mut self, depth: usize) -> Option<Value> {
        let mut left = self.one(depth)?;
        while self.takes(Token::And) {
            left = json!({ "type": "and", "left": left, "right": self.one(depth)? });
        }
        Some(left)
    }

    fn one(&mut self, depth: usize) -> Option<Value> {
        let mut negations = 0;
        while self.takes(Token::Not) {
            negations += 1;
        }
        if depth > MAX_DEPTH || negations > MAX_DEPTH {
            return None;
        }
        let mut node = match self.tokens.get(self.at)?.clone() {
            Token::Name(name) => {
                self.at += 1;
                json!({ "type": "identifier", "name": name })
            }
            Token::Open => {
                self.at += 1;
                let inner = self.either(depth + 1)?;
                self.takes(Token::Close).then_some(inner)?
            }
            _ => return None,
        };
        for _ in 0..negations {
            node = json!({ "type": "not", "node": node });
        }
        Some(node)
    }
}

/// Reads a condition; an empty one means always, as Null.
pub fn parse_when(text: &str) -> Result<Value, &'static str> {
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    let read = || {
        let mut parser = Parser { tokens: tokens(text)?, at: 0 };
        let node = parser.either(0)?;
        (parser.at == parser.tokens.len()).then_some(node)
    };
    read().ok_or("Use variables with !, &&, ||, and parentheses.")
}

/// Names in a condition that the app does not know.
pub fn unknown_names(node: &Value) -> Vec<String> {
    fn collect(node: &Value, found: &mut Vec<String>) {
        if let Some(name) = node["name"].as_str() {
            found.push(name.into());
        }
        ["node", "left", "right"].iter().filter(|part| node[**part].is_object()).for_each(|part| collect(&node[*part], found));
    }
    let mut found = Vec::new();
    collect(node, &mut found);
    found.retain(|name| !contract().keybinding_when.contains(name));
    found.sort();
    found.dedup();
    found
}

pub fn label(command: &str) -> String {
    if let Some((_, name)) = contract().keybinding_commands.iter().find(|(known, _)| known == command) {
        return name.clone();
    }
    let script = command.strip_prefix("script.").and_then(|rest| rest.strip_suffix(".run"));
    match script {
        Some(script) => format!("Run Script: {}", title_case(script)),
        None => command.split('.').map(title_case).collect::<Vec<_>>().join(": "),
    }
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().collect::<String>() + chars.as_str())
}

fn title_case(part: &str) -> String {
    let mut spaced = String::new();
    let mut before = ' ';
    for c in part.chars() {
        if c.is_ascii_uppercase() && (before.is_ascii_lowercase() || before.is_ascii_digit()) {
            spaced.push(' ');
        }
        spaced.push(c);
        before = c;
    }
    let words = spaced.split(|c: char| c == '-' || c == '_' || c.is_whitespace()).filter(|word| !word.is_empty());
    words.map(capitalize).collect::<Vec<_>>().join(" ")
}

const GROUPS: [(&str, &[&str]); 7] = [
    ("Navigation", &["navigation", "sidebar", "rightPanel", "commandPalette", "filePicker", "projectSearch", "editor"]),
    ("Threads", &["thread", "chat", "pullRequest"]),
    ("Composer", &["composer", "modelPicker"]),
    ("Terminal", &["terminal"]),
    ("Preview & diff", &["preview", "diff"]),
    ("Appearance", &["theme", "appearance", "themeEditor"]),
    ("Project scripts", &["script"]),
];

/// Rows under their headings, in the order of the page.
pub fn groups(rows: &[Row]) -> Vec<(&'static str, Vec<usize>)> {
    let place = |row: &Row| {
        let prefix = row.command.split('.').next().unwrap_or_default();
        GROUPS.iter().position(|(_, prefixes)| prefixes.contains(&prefix)).unwrap_or(GROUPS.len())
    };
    (0..=GROUPS.len())
        .map(|group| (GROUPS.get(group).map_or("Other", |(title, _)| title), rows.iter().enumerate().filter(|(_, row)| place(row) == group).map(|(index, _)| index).collect()))
        .filter(|(_, rows): &(_, Vec<usize>)| !rows.is_empty())
        .collect()
}

/// The keys a shortcut means on this system, to tell two apart.
fn chord(shortcut: &Value, is_mac: bool) -> (String, bool, bool, bool, bool) {
    let held = |field: &str| shortcut[field] == true;
    (shortcut["key"].as_str().unwrap_or_default().into(), held("metaKey") || held("modKey") && is_mac, held("ctrlKey") || held("modKey") && !is_mac, held("shiftKey"), held("altKey"))
}

fn may_meet(left: &str, right: &str) -> bool {
    let always = |when: &str| when.is_empty() || when == "true";
    left != "false" && right != "false" && (always(left) || always(right) || left == right)
}

/// Names of other commands that would take these keys under the same condition.
pub fn conflicts(rows: &[Row], except: Option<&Row>, key: &str, when: &str, is_mac: bool) -> Vec<String> {
    let Some(wanted) = parse(key).map(|shortcut| chord(&shortcut, is_mac)) else { return vec![] };
    let is_same = |row: &Row| except.is_some_and(|except| (&except.command, &except.key, &except.when) == (&row.command, &row.key, &row.when));
    let takes = |row: &&Row| row.is_bound && !is_same(row) && may_meet(&row.when, when) && parse(&row.key).is_some_and(|shortcut| chord(&shortcut, is_mac) == wanted);
    let mut found: Vec<String> = rows.iter().filter(takes).map(|row| label(&row.command)).collect();
    found.sort();
    found.dedup();
    found
}

/// Every binding, and every command without one.
pub fn rows(keybindings: &[Value], is_mac: bool) -> Vec<Row> {
    let written = |binding: &Value| (binding["command"].as_str().unwrap_or_default().to_owned(), input(&binding["shortcut"]), when(&binding["whenAst"]));
    let bound: Vec<_> = keybindings.iter().map(written).collect();
    let defaults: Vec<_> = contract().keybinding_defaults.iter().map(written).collect();
    let mut rows: Vec<Row> = Vec::new();
    for (command, key, condition) in &bound {
        if rows.iter().any(|row| (&row.command, &row.key, &row.when) == (command, key, condition)) {
            continue;
        }
        let is_free = |default: &&&(String, String, String)| !bound.iter().any(|other| other.0 == default.0 && other.1 == default.1 && (other.2 == default.2 || other.2 == "false"));
        let find = |matches: &dyn Fn(&&(String, String, String)) -> bool| defaults.iter().filter(matches).find(|default| is_free(&default)).or_else(|| defaults.iter().find(matches));
        let exact = defaults.iter().find(|default| (&default.0, &default.1, &default.2) == (command, key, condition));
        // An edited row does not say which default it replaced. One the command still has cannot be it.
        let default = exact
            .or_else(|| defaults.iter().find(|default| condition == "false" && default.0 == *command && default.1 == *key))
            .or_else(|| find(&|default| default.0 == *command && default.2 == *condition))
            .or_else(|| find(&|default| default.0 == *command));
        rows.push(Row {
            command: command.clone(),
            key: key.clone(),
            when: condition.clone(),
            source: if command.starts_with("script.") { Source::Project } else if exact.is_some() { Source::Default } else { Source::Custom },
            is_unassigned: condition == "false" && default.is_some_and(|default| default.1 == *key),
            default_key: default.map(|default| default.1.clone()),
            default_when: default.map(|default| default.2.clone()).unwrap_or_default(),
            is_bound: true,
            conflicts: vec![],
        });
    }
    for (command, _) in &contract().keybinding_commands {
        if !bound.iter().any(|binding| binding.0 == *command) {
            rows.push(Row { command: command.clone(), key: String::new(), when: String::new(), source: Source::Default, is_unassigned: true, default_key: None, default_when: String::new(), is_bound: false, conflicts: vec![] });
        }
    }
    let found: Vec<_> = rows.iter().map(|row| conflicts(&rows, Some(row), &row.key, &row.when, is_mac)).collect();
    rows.iter_mut().zip(found).for_each(|(row, found)| row.conflicts = found);
    let usage = ["usage.open", "usage.tokens", "usage.limits", "usage.period.day", "usage.period.week", "usage.period.month", "usage.period.quarter"];
    // Signs come before digits, and those before letters, as in the web app's order.
    let order = |key: &str| key.chars().map(|c| (c.is_ascii_digit() as u8 + 2 * c.is_alphabetic() as u8, c)).collect::<Vec<_>>();
    let place = |row: &Row| match usage.iter().position(|command| *command == row.command) {
        Some(at) => (usage[1].to_lowercase(), usage[1].to_owned(), at, order(&row.key)),
        None => (row.command.to_lowercase(), row.command.clone(), 0, order(&row.key)),
    };
    rows.sort_by_key(place);
    rows
}

/// Keys as people read them, one per cap.
pub fn caps(key: &str, is_mac: bool) -> Vec<String> {
    let Some(shortcut) = parse(key) else { return vec![] };
    let held = |field: &str| shortcut[field] == true;
    let (meta, ctrl) = (held("metaKey") || held("modKey") && is_mac, held("ctrlKey") || held("modKey") && !is_mac);
    let names: [(bool, &str); 4] = if is_mac { [(ctrl, "⌃"), (held("altKey"), "⌥"), (held("shiftKey"), "⇧"), (meta, "⌘")] } else { [(ctrl, "Ctrl"), (held("altKey"), "Alt"), (held("shiftKey"), "Shift"), (meta, "Meta")] };
    let mut caps: Vec<String> = names.iter().filter(|(held, _)| *held).map(|(_, name)| name.to_string()).collect();
    caps.push(match shortcut["key"].as_str().unwrap_or_default() {
        " " => "Space".into(),
        "escape" => "Esc".into(),
        "arrowup" => "Up".into(),
        "arrowdown" => "Down".into(),
        "arrowleft" => "Left".into(),
        "arrowright" => "Right".into(),
        "pageup" => "PageUp".into(),
        "pagedown" => "PageDown".into(),
        key => capitalize(key),
    });
    caps
}

pub fn matches(row: &Row, query: &str, is_mac: bool) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let shown = caps(&row.key, is_mac);
    let is_plus = parse(&row.key).is_some_and(|shortcut| shortcut["key"] == "+");
    if query == "+" {
        return is_plus;
    }
    let word = |word: &str| match word {
        "cmd" | "command" | "⌘" => "meta".to_owned(),
        "control" | "⌃" => "ctrl".into(),
        "option" | "⌥" => "alt".into(),
        "⇧" => "shift".into(),
        "escape" => "esc".into(),
        word => word.into(),
    };
    let mut spaced = query.clone();
    for sign in ["⌘", "⌃", "⌥", "⇧"] {
        spaced = spaced.replace(sign, &format!(" {sign} "));
    }
    let mut words: Vec<String> = spaced.split(|c: char| c == '+' || c.is_whitespace()).filter(|part| !part.is_empty()).map(word).collect();
    let dense: String = query.split_whitespace().collect();
    if dense.starts_with('+') || dense.contains("++") || ["⌘+", "⌃+", "⌥+", "⇧+"].iter().any(|end| dense.ends_with(end)) {
        words.push("+".into());
    }
    let mut parts: Vec<String> = row.key.split('+').chain(shown.iter().map(String::as_str)).map(|part| word(&part.to_lowercase())).collect();
    if is_plus {
        parts.push("+".into());
    }
    let by_keys = row.is_bound && !words.is_empty() && words.iter().all(|word| parts.contains(word));
    let state = if row.is_unassigned { "Unassigned" } else if row.when.is_empty() { "Always" } else { "" };
    let shown = shown.join(if is_mac { "" } else { "+" });
    by_keys || [&row.command, &label(&row.command), &row.key, &row.when, &format!("{:?}", row.source), state, &shown].iter().any(|text| text.to_lowercase().contains(&query))
}
