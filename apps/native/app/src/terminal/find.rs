//! Search through a terminal's whole output.
use regex::{Regex, RegexBuilder};

/// A match: its row counted from the start of the history, and its bytes in that row.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub row: usize,
    pub start: usize,
    pub end: usize,
}

fn pattern(query: &str) -> Option<Regex> {
    let mut pattern = String::new();
    for character in query.trim().chars() {
        match character {
            _ if character.is_whitespace() => {
                if !pattern.ends_with(r"\s+") {
                    pattern.push_str(r"\s+");
                }
            }
            '\'' | '‘' | '’' => pattern.push_str("['‘’]"),
            '"' | '“' | '”' => pattern.push_str("[\"“”]"),
            _ => pattern.push_str(&regex::escape(character.encode_utf8(&mut [0; 4]))),
        }
    }
    if pattern.is_empty() { None } else { RegexBuilder::new(&pattern).case_insensitive(true).build().ok() }
}

/// Finds `query` in `text`, whose first line is row `first`.
pub fn find(query: &str, text: &str, first: usize) -> Vec<Match> {
    let Some(pattern) = pattern(query) else { return vec![] };
    let rows = text.lines().enumerate();
    rows.flat_map(|(row, line)| pattern.find_iter(line).map(move |found| Match { row: first + row, start: found.start(), end: found.end() })).collect()
}

/// The match after or before the current one, going round. Output may have come or gone since `current` was found.
pub fn step(matches: &[Match], current: Option<&Match>, forward: bool) -> Option<usize> {
    let count = matches.len();
    if count == 0 {
        return None;
    }
    let place = |found: &Match| (found.row, found.start);
    let at = current.map_or(count, |current| matches.partition_point(|found| place(found) < place(current)));
    let is_there = current.is_some_and(|current| matches.get(at).is_some_and(|found| place(found) == place(current)));
    Some(if forward { (at + usize::from(is_there)) % count } else { (at + count - 1) % count })
}
