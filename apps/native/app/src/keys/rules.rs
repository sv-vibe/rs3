//! Keybinding rules: their syntax, their conditions and which of them applies. Ports
//! `packages/shared/src/keybindings.ts` and `apps/web/src/keybindings.ts`; `cases.json` holds what
//! those answer to generated input.
use super::press::{Press, bracket, normalize};
use serde::Deserialize;
use serde_json::Value;
use std::{borrow::Cow, collections::{HashMap, HashSet}, sync::LazyLock};

const MAX_RULES: usize = 256;
const MAX_DEPTH: usize = 64;
/// The condition that Enter alone does not send what is written now.
pub const NEEDS_MODIFIER: &str = "composerRequiresModifier";

/// Every command of the contract, with the name Settings gives it.
pub static COMMANDS: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| serde_json::from_str(include_str!("commands.json")).expect("the bundled commands are JSON"));
pub static DEFAULTS: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rules: Vec<Written> = serde_json::from_str(include_str!("defaults.json")).expect("the bundled rules are JSON");
    rules.iter().filter_map(Written::compile).collect()
});

/// `mod` is Cmd on macOS and Ctrl elsewhere.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shortcut {
    pub key: String,
    pub meta_key: bool,
    pub ctrl_key: bool,
    pub shift_key: bool,
    pub alt_key: bool,
    pub mod_key: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum When {
    Identifier { name: String },
    Not { node: Box<When> },
    And { left: Box<When>, right: Box<When> },
    Or { left: Box<When>, right: Box<When> },
}

/// A rule as the server sends it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub command: String,
    pub shortcut: Shortcut,
    pub when_ast: Option<When>,
}

/// A rule as it stands in `keybindings.json`.
#[derive(Clone, Debug, Deserialize)]
pub struct Written {
    key: String,
    command: String,
    when: Option<String>,
}

impl Written {
    pub fn compile(&self) -> Option<Rule> {
        let when_ast = match &self.when {
            Some(text) => Some(When::parse(text)?),
            None => None,
        };
        Some(Rule { command: self.command.clone(), shortcut: Shortcut::parse(&self.key)?, when_ast })
    }
}

impl Rule {
    /// Where Enter alone does not send, Ctrl+Enter does, and its other uses need Shift as well.
    fn shortcut(&self, needs_modifier: bool) -> Cow<'_, Shortcut> {
        let moves = ["composer.sendAlternate", "composer.sendBackground", "composer.sendAndNextThread"].contains(&self.command.as_str());
        if needs_modifier && moves && self.shortcut == (Shortcut { key: "enter".into(), mod_key: true, ..Default::default() }) {
            return Cow::Owned(Shortcut { shift_key: true, ..self.shortcut.clone() });
        }
        Cow::Borrowed(&self.shortcut)
    }
}

impl Shortcut {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.to_lowercase();
        let mut tokens: Vec<&str> = text.split('+').map(str::trim).collect();
        let given = tokens.len();
        while tokens.last() == Some(&"") {
            tokens.pop();
        }
        match given - tokens.len() {
            0 => {}
            // `mod++` is the plus key.
            2 => tokens.push("+"),
            _ => return None,
        }
        let mut shortcut = Self::default();
        for token in tokens {
            match token {
                "cmd" | "meta" => shortcut.meta_key = true,
                "ctrl" | "control" => shortcut.ctrl_key = true,
                "shift" => shortcut.shift_key = true,
                "alt" | "option" => shortcut.alt_key = true,
                "mod" => shortcut.mod_key = true,
                key if key.is_empty() || !shortcut.key.is_empty() || key.contains(char::is_whitespace) => return None,
                "space" => shortcut.key = " ".into(),
                "esc" => shortcut.key = "escape".into(),
                key => shortcut.key = key.into(),
            }
        }
        (!shortcut.key.is_empty()).then_some(shortcut)
    }

    pub fn meta(&self, mac: bool) -> bool {
        self.meta_key || self.mod_key && mac
    }

    pub fn ctrl(&self, mac: bool) -> bool {
        self.ctrl_key || self.mod_key && !mac
    }

    /// `keys` are what the press can stand for.
    pub fn is_pressed(&self, press: &Press, keys: &[String], mac: bool) -> bool {
        keys.contains(&self.key) && press.meta == self.meta(mac) && press.ctrl == self.ctrl(mac) && press.shift == self.shift_key && press.alt == self.alt_key
    }

    /// The same for two shortcuts that the same keys press.
    fn claim(&self, mac: bool) -> (&str, bool, bool, bool, bool) {
        (&self.key, self.meta(mac), self.ctrl(mac), self.shift_key, self.alt_key)
    }

    /// What a keyboard shows on the keys, such as `Ctrl` and `K`.
    pub fn parts(&self, mac: bool) -> Vec<String> {
        let names = if mac { ["\u{2303}", "\u{2325}", "\u{21e7}", "\u{2318}"] } else { ["Ctrl", "Alt", "Shift", "Meta"] };
        let held = [self.ctrl(mac), self.alt_key, self.shift_key, self.meta(mac)];
        let mut parts: Vec<String> = names.iter().zip(held).filter(|(_, held)| *held).map(|(name, _)| name.to_string()).collect();
        parts.push(match self.key.as_str() {
            " " => "Space".into(),
            "escape" => "Esc".into(),
            "arrowup" => "Up".into(),
            "arrowdown" => "Down".into(),
            "arrowleft" => "Left".into(),
            "arrowright" => "Right".into(),
            "pageup" => "PageUp".into(),
            "pagedown" => "PageDown".into(),
            key => {
                let mut letters = key.chars();
                letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
            }
        });
        parts
    }

}

#[derive(PartialEq)]
enum Token<'a> {
    Name(&'a str),
    Not,
    And,
    Or,
    Open,
    Close,
}

impl When {
    pub fn parse(text: &str) -> Option<Self> {
        let tokens = tokens(text)?;
        let mut parser = Parser { tokens: &tokens, at: 0 };
        let node = parser.or(0)?;
        (parser.at == tokens.len()).then_some(node)
    }

    pub fn holds(&self, facts: &dyn Fn(&str) -> bool) -> bool {
        match self {
            When::Identifier { name } => match name.as_str() {
                "true" => true,
                "false" => false,
                name => facts(name),
            },
            When::Not { node } => !node.holds(facts),
            When::And { left, right } => left.holds(facts) && right.holds(facts),
            When::Or { left, right } => left.holds(facts) || right.holds(facts),
        }
    }

    /// The names that must hold for this to hold, taking the first way of several.
    fn required<'a>(&'a self, names: &mut Vec<&'a str>) {
        match self {
            When::And { left, right } => {
                left.required(names);
                right.required(names);
            }
            When::Or { left, .. } => left.required(names),
            When::Identifier { name } => names.push(name),
            When::Not { .. } => {}
        }
    }
}

fn tokens(text: &str) -> Option<Vec<Token<'_>>> {
    let mut tokens = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let (token, length) = match first {
            '!' => (Token::Not, 1),
            '(' => (Token::Open, 1),
            ')' => (Token::Close, 1),
            '&' if rest.starts_with("&&") => (Token::And, 2),
            '|' if rest.starts_with("||") => (Token::Or, 2),
            c if c.is_ascii_alphabetic() || c == '_' => {
                let length = rest.find(|c: char| !(c.is_ascii_alphanumeric() || "_.-".contains(c))).unwrap_or(rest.len());
                (Token::Name(&rest[..length]), length)
            }
            _ => return None,
        };
        tokens.push(token);
        rest = rest[length..].trim_start();
    }
    Some(tokens)
}

struct Parser<'a> {
    tokens: &'a [Token<'a>],
    at: usize,
}

impl Parser<'_> {
    fn take(&mut self, token: Token) -> bool {
        let found = self.tokens.get(self.at) == Some(&token);
        self.at += usize::from(found);
        found
    }

    fn or(&mut self, depth: usize) -> Option<When> {
        let mut left = self.and(depth)?;
        while self.take(Token::Or) {
            left = When::Or { left: left.into(), right: self.and(depth)?.into() };
        }
        Some(left)
    }

    fn and(&mut self, depth: usize) -> Option<When> {
        let mut left = self.unary(depth)?;
        while self.take(Token::And) {
            left = When::And { left: left.into(), right: self.unary(depth)?.into() };
        }
        Some(left)
    }

    fn unary(&mut self, depth: usize) -> Option<When> {
        let mut negations = 0;
        while self.take(Token::Not) {
            negations += 1;
        }
        if negations > MAX_DEPTH || depth > MAX_DEPTH {
            return None;
        }
        let node = if let Some(Token::Name(name)) = self.tokens.get(self.at) {
            self.at += 1;
            When::Identifier { name: (*name).into() }
        } else if self.take(Token::Open) {
            let node = self.or(depth + 1)?;
            self.take(Token::Close).then_some(node)?
        } else {
            return None;
        };
        Some((0..negations).fold(node, |node, _| When::Not { node: node.into() }))
    }
}

/// The project script a command such as `script.test.run` starts.
pub fn script(command: &str) -> Option<&str> {
    let id = command.strip_prefix("script.")?.strip_suffix(".run")?;
    let fits = (1..=24).contains(&id.len()) && !id.starts_with('-') && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    fits.then_some(id)
}

/// Reads the rules of a server's configuration. One that this version does not know would only
/// shadow others, so it is left out.
pub fn read(rules: &Value) -> Vec<Rule> {
    let known = |rule: &Rule| COMMANDS.contains_key(rule.command.as_str()) || script(&rule.command).is_some();
    rules.as_array().into_iter().flatten().filter_map(|rule| Rule::deserialize(rule).ok()).filter(known).collect()
}

/// The defaults of all commands `custom` does not mention, then `custom`.
pub fn with_defaults(custom: Vec<Rule>) -> Vec<Rule> {
    let named: HashSet<&str> = custom.iter().map(|rule| rule.command.as_str()).collect();
    let mut rules: Vec<Rule> = DEFAULTS.iter().filter(|rule| !named.contains(rule.command.as_str())).cloned().collect();
    rules.extend(custom);
    rules.drain(..rules.len().saturating_sub(MAX_RULES));
    rules
}

/// What a press asks for, given the state of the window.
pub struct Asked<'a> {
    pub press: &'a Press,
    pub mac: bool,
    pub facts: &'a dyn Fn(&str) -> bool,
    /// Commands the caller can run. A press that no rule binds to one of them asks for nothing.
    pub handles: &'a dyn Fn(&str) -> bool,
}

impl Asked<'_> {
    /// The command of the last rule that matches.
    pub fn command<'r>(&self, rules: &'r [Rule]) -> Option<&'r str> {
        if self.press.key.to_lowercase() == "i\u{307}" {
            // A rule that names the letter itself blocks the plain "i", whether or not it can run.
            return self.find(rules, false, &|_| true).or_else(|| self.find(rules, true, self.handles));
        }
        self.find(rules, false, self.handles)
    }

    fn find<'r>(&self, rules: &'r [Rule], dotted: bool, handles: &dyn Fn(&str) -> bool) -> Option<&'r str> {
        let (press, keys) = (self.press, self.press.keys(self.mac, dotted));
        let matches = |shortcut: &Shortcut| shortcut.is_pressed(press, &keys, self.mac);
        let mut found: Vec<(usize, &Rule)> = rules.iter().enumerate().rev().filter(|(_, rule)| [false, true].iter().any(|needs| matches(&rule.shortcut(*needs)))).collect();
        if !found.iter().any(|(_, rule)| handles(&rule.command)) {
            return None;
        }
        // A symbol as typed comes first, then the bracket a brace stands for, then the key's place.
        let (typed, bracket) = (normalize(&press.key), bracket(press));
        let is_symbol = bracket.is_some() || typed.len() == 1 && "`\\[],0123456789=-.';/".contains(&typed);
        found.sort_by_key(|(_, rule)| if is_symbol && rule.shortcut.key == typed { 0 } else if Some(rule.shortcut.key.as_str()) == bracket { 1 } else { 2 });
        let needs_modifier = (self.facts)(NEEDS_MODIFIER);
        found.into_iter().find(|(_, rule)| matches(&rule.shortcut(needs_modifier)) && rule.when_ast.as_ref().is_none_or(|when| when.holds(self.facts))).map(|(_, rule)| rule.command.as_str())
    }

    /// App commands follow `rules`, project scripts follow `active`: the rules of the environment
    /// the open thread lives in.
    pub fn command_or_script<'r>(&self, rules: &'r [Rule], active: &'r [Rule]) -> Option<&'r str> {
        let own = self.command(rules);
        if own.is_some_and(|command| script(command).is_none()) {
            return own;
        }
        let scripts = Asked { handles: &|command| script(command).is_some() && (self.handles)(command), ..*self };
        let found = scripts.command(active).filter(|command| script(command).is_some())?;
        // An app shortcut the caller cannot run still shadows a script on the same keys.
        let shadow = own.or_else(|| Asked { handles: &|_| true, ..*self }.command(rules));
        shadow.filter(|command| script(command).is_none()).or(Some(found))
    }
}

/// The shortcuts that run a command in this state, best first: a later rule takes its keys away.
pub fn shortcuts<'r>(rules: &'r [Rule], command: &str, mac: bool, facts: &dyn Fn(&str) -> bool) -> Vec<Cow<'r, Shortcut>> {
    let needs_modifier = facts(NEEDS_MODIFIER);
    let applies = |rule: &Rule| rule.when_ast.as_ref().is_none_or(|when| when.holds(facts));
    rules.iter().enumerate().rev().filter_map(|(at, rule)| {
        if rule.command != command || !applies(rule) {
            return None;
        }
        let shortcut = rule.shortcut(needs_modifier);
        let taken = rules[at + 1..].iter().any(|later| {
            later.shortcut.key == shortcut.key && later.shortcut(needs_modifier).claim(mac) == shortcut.claim(mac) && applies(later)
        });
        (!taken).then_some(shortcut)
    }).collect()
}

/// The names besides `facts` that hold where a command's latest usable rule applies, so a label can
/// show a shortcut that only works there.
pub fn place<'r>(rules: &'r [Rule], command: &str, mac: bool, facts: &dyn Fn(&str) -> bool) -> Vec<&'r str> {
    for rule in rules.iter().rev().filter(|rule| rule.command == command) {
        let mut names = Vec::new();
        if let Some(when) = &rule.when_ast {
            when.required(&mut names);
        }
        names.retain(|name| !["isMac", "isDesktop", "isWeb", "true", "false"].contains(name));
        if !shortcuts(rules, command, mac, &|name| names.contains(&name) || facts(name)).is_empty() {
            return names;
        }
    }
    vec![]
}
