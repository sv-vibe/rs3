//! Message box triggers and ranking. Offsets in the editor are UTF-8 bytes.
mod rank;
pub use rank::*;
use regex::Regex;
use std::sync::LazyLock;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Slash, Skill, Path, Request }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trigger<'a> {
    pub kind: Kind,
    pub start: usize,
    pub query: &'a str,
}

fn currency(c: char) -> bool { c.general_category() == GeneralCategory::CurrencySymbol }
fn script(c: char) -> bool {
    static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{P}\p{S}]").unwrap());
    matches!(c, '　'..='〿' | '＀'..='￯' | '،' | '؛' | '؟' | '۔') && MARK.is_match(c.encode_utf8(&mut [0; 4]))
}

fn money(query: &str) -> bool {
    static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
        let amount = r"[0-9][0-9,._]*(?:[kK]|[mMbBtT]n?|[eE][0-9]+)?";
        Regex::new(&format!(r#"^\.?{amount}(?:[-–]\p{{Sc}}?(?:{amount})?)?(?:\+[A-Za-z]*|%)?(?:/(?:[0-9]+(?:\.[0-9]+)?)?[A-Za-z]*)*[.,;:!?\p{{Pe}}*~"'«“‘‹’”»›…]*$"#)).unwrap()
    });
    AMOUNT.is_match(query)
}

fn space(c: char) -> bool { c != '\u{85}' && c.is_whitespace() || c == '\u{feff}' }

pub fn trigger(text: &str, cursor: usize) -> Option<Trigger<'_>> {
    static REQUEST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[\p{L}\p{N}][\p{L}\p{M}\p{N}_-]*)?$").unwrap());
    static COLON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[\p{L}\p{N}_-]|$)").unwrap());
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^:]:[0-9]+(?:-[0-9]+)?[^a-zA-Z0-9_/\\]*$").unwrap());
    let token = text.get(..cursor)?.rsplit(space).next()?;
    let first = token.chars().next()?;
    let hit = |kind, query: &str, width| Trigger { kind, query: &text[cursor-query.len()..cursor], start: cursor-query.len()-width };
    if let Some(q) = token.strip_prefix('/') {
        return (!q.contains(['/', '\\']) && !text[cursor..].split(space).next()?.contains(['/', '\\'])).then(|| hit(Kind::Slash, q, 1));
    }
    if first != '@' && !currency(first) && let Some((before, q)) = token.rsplit_once('#')
        && before.chars().next_back().is_none_or(|c| script(c) || c.general_category() == GeneralCategory::OpenPunctuation) && REQUEST.is_match(q) {
        return Some(hit(Kind::Request, q, 1));
    }
    let tail = token.rsplit(script).next()?;
    if let Some(q) = tail.strip_prefix(':') && COLON.is_match(q) { return Some(hit(Kind::Skill, q, 1)); }
    if let Some(c) = tail.chars().next().filter(|c| currency(*c)) {
        let q = &tail[c.len_utf8()..];
        return (!money(q)).then(|| hit(Kind::Skill, q, c.len_utf8()));
    }
    let at = token.rmatch_indices('@').find(|(i, _)| *i == 0 || &token[..*i] == "(" || token[..*i].ends_with(script))?.0;
    let q = &token[at+1..];
    if LINE.is_match(q) || at == 1 && q.matches(')').count() > q.matches('(').count() { return None; }
    Some(hit(Kind::Path, q, 1))
}

pub fn side_prompt(text: &str) -> Option<&str> {
    static SIDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^/(side|btw)(?:\s|$)").unwrap());
    let text = text.trim();
    let command = SIDE.captures(text)?.get(1)?;
    let mut rest = &text[command.end()..];
    if command.as_str().eq_ignore_ascii_case("btw") {
        loop {
            let next = rest.trim_start_matches(|c| c != '\n' && space(c));
            let Some(repeated) = SIDE.captures(next).and_then(|caps| caps.get(1)).filter(|m| m.as_str().eq_ignore_ascii_case("btw")) else { break };
            rest = &next[repeated.end()..];
        }
    }
    Some(rest.trim())
}
pub mod requests;
#[cfg(test)]
mod tests;

pub fn instructions(text: &str) -> &str {
    static HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)^\u{feff}?---[ \t]*(?:\r\n|\r|\n)(?:.*?(?:\r\n|\r|\n))??(?:---|\.\.\.)[ \t]*(?:\r|\n|$)").unwrap());
    text[HEADER.find(text).map_or(0, |m| m.end())..].trim()
}

mod secret;
pub use secret::{secret, valid_key};

/// While editing, the last word still belongs to the skill menu.
pub fn skill_ranges(text: &str, editing: bool) -> impl Iterator<Item=std::ops::Range<usize>> + '_ {
    static SKILL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Sc}([a-zA-Z0-9][a-zA-Z0-9_-]*(?::[a-zA-Z0-9_-]+)*)").unwrap());
    SKILL.captures_iter(text).filter_map(move |caps| {
        let range = caps.get(0)?.range();
        let name = &caps[1];
        if !name.bytes().any(|b| b.is_ascii_alphabetic()) || money(name) { return None; }
        let before = text[..range.start].trim_end_matches(['*','~']).chars().next_back();
        if before.is_some_and(|c| !space(c) && !script(c)) { return None; }
        let after = &text[range.end..];
        if editing && matches!(after, "" | ":") { return None; }
        let tail = after.trim_start_matches(|c| "*~.,;:!?…)]}\"'’”»".contains(c));
        tail.chars().next().is_none_or(|c| space(c) || script(c)).then_some(range)
    })
}
