//! Approval text as it will run. Ports `approvalTextParts` of `threadRequests.ts`: characters a
//! screen would not draw are named, and a text too long to show loses its middle, never its end.
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

const LENGTH: usize = 100_000;
const RUNS: usize = 2_000;
const TAIL_LENGTH: usize = 4_000;
const TAIL_RUNS: usize = 200;

static UNDRAWN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\x00-\x08\x0B-\x1F\x7F-\x{9F}\p{Zl}\p{Zp}\p{Cf}\p{Default_Ignorable_Code_Point}]").unwrap());
static PICTURE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{Extended_Pictographic}&&\p{Emoji}]$").unwrap());
static SKIN_TONE_BASE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Emoji_Modifier_Base}$").unwrap());

const JOINER: char = '\u{200d}';
const TEXT_SELECTOR: char = '\u{fe0e}';
const EMOJI_SELECTOR: char = '\u{fe0f}';
const KEYCAP: char = '\u{20e3}';

/// Text to draw, and which parts of it are names of characters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Named {
    pub text: String,
    pub names: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub start: Named,
    /// How many characters are left out, and the end of the text after them.
    pub cut: Option<(usize, Named)>,
}

fn is_skin_tone(c: char) -> bool {
    ('\u{1f3fb}'..='\u{1f3ff}').contains(&c)
}

fn matches(pattern: &Regex, c: char) -> bool {
    pattern.is_match(c.encode_utf8(&mut [0; 4]))
}

fn is_picture(c: Option<char>) -> bool {
    c.is_some_and(|c| !is_skin_tone(c) && matches(&PICTURE, c))
}

/// Whether the character between `before` and `after` belongs to an emoji and so is drawn.
fn inside_emoji(before: &str, c: char, after: &str) -> bool {
    let mut back = before.chars().rev();
    let (last, next) = (back.next(), after.chars().next());
    match c {
        TEXT_SELECTOR | EMOJI_SELECTOR => {
            is_picture(last) || (c == EMOJI_SELECTOR && next == Some(KEYCAP) && last.is_some_and(|c| c.is_ascii_digit() || c == '#' || c == '*'))
        }
        JOINER if is_picture(next) => match last {
            Some(EMOJI_SELECTOR) => is_picture(back.next()),
            Some(tone) if is_skin_tone(tone) => back.next().is_some_and(|base| matches(&SKIN_TONE_BASE, base)),
            last => is_picture(last),
        },
        _ => false,
    }
}

fn name(c: char) -> String {
    match c {
        '\r' => "\\r".into(),
        '\u{8}' => "\\b".into(),
        '\u{1b}' => "\\e".into(),
        c => format!("U+{:04X}", c as u32),
    }
}

/// Names what is undrawn, up to `runs` runs of it. Also returns where in `text` it stopped.
fn scan(text: &str, runs: usize) -> (Named, usize) {
    let mut named = Named::default();
    let mut at = 0;
    for found in UNDRAWN.find_iter(text) {
        let c = found.as_str().chars().next().unwrap_or_default();
        if inside_emoji(&text[..found.start()], c, &text[found.end()..]) {
            continue;
        }
        let continues = found.start() == at && !named.names.is_empty();
        if !continues {
            if named.names.len() == runs {
                named.text.push_str(&text[at..found.start()]);
                return (named, found.start());
            }
            named.text.push_str(&text[at..found.start()]);
            named.names.push(named.text.len()..named.text.len());
        }
        named.text.push_str(&name(c));
        if let Some(run) = named.names.last_mut() {
            run.end = named.text.len();
        }
        at = found.end();
    }
    named.text.push_str(&text[at..]);
    (named, text.len())
}

pub fn shown(text: &str) -> Shown {
    limited(text, LENGTH, RUNS, TAIL_LENGTH, TAIL_RUNS)
}

fn limited(text: &str, length: usize, runs: usize, tail_length: usize, tail_runs: usize) -> Shown {
    // Bytes bound the characters, so an ordinary text is not counted.
    let head = match text.char_indices().nth(length).filter(|_| text.len() > length) {
        Some(_) => text.char_indices().nth(length - tail_length).map_or(text.len(), |(at, _)| at),
        None => text.len(),
    };
    let (start, stop) = scan(&text[..head], runs);
    if stop == text.len() {
        return Shown { start, cut: None };
    }
    let mut from = text.char_indices().rev().take(tail_length).last().map_or(0, |(at, _)| at).max(stop);
    let marks: Vec<usize> = UNDRAWN.find_iter(&text[from..]).map(|found| from + found.start()).collect();
    if marks.len() > tail_runs {
        from = marks[marks.len() - tail_runs];
    }
    let (end, _) = scan(&text[from..], usize::MAX);
    Shown { start, cut: Some((text[stop..from].chars().count(), end)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undrawn_characters_are_named_and_emoji_stay_whole() {
        let named = shown("rm\u{200b}\u{202e} -rf\r\u{1b}[0m 👩‍💻 ❤️ 1️⃣ 👍🏽‍x\n\tend").start;
        assert_eq!(named.text, "rmU+200BU+202E -rf\\r\\e[0m 👩‍💻 ❤️ 1️⃣ 👍🏽U+200Dx\n\tend");
        assert_eq!(named.names.iter().map(|run| &named.text[run.clone()]).collect::<Vec<_>>(), ["U+200BU+202E", "\\r\\e", "U+200D"]);
    }

    #[test]
    fn a_long_text_loses_its_middle_and_keeps_its_end() {
        let text = format!("{}é{}; rm -rf /", "a".repeat(60), "b".repeat(80));
        let shown = limited(&text, 100, 9, 20, 9);
        let (hidden, end) = shown.cut.unwrap();
        assert_eq!(shown.start.text.chars().count() + hidden + end.text.chars().count(), text.chars().count());
        assert!(end.text.ends_with("; rm -rf /"));
        assert!(limited(&"\0a".repeat(30), 100, 5, 20, 3).cut.unwrap().1.text.matches("U+0000").count() == 3);
    }
}
