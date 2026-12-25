//! Cuts input into writes the server takes.
use fancy_regex::Regex;
use std::sync::LazyLock;

/// The most one write may carry, in UTF-16 units.
const MOST: usize = 65_536;

const PASTE_START: &str = "\x1b[200~";
pub const PASTE_END: &str = "\x1b[201~";

/// Pieces of `data` that each fit one write.
pub fn pieces(data: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let (mut start, mut units) = (0, 0);
    for (at, character) in data.char_indices() {
        if units + character.len_utf16() > MOST {
            pieces.push(&data[start..at]);
            (start, units) = (at, 0);
        }
        units += character.len_utf16();
    }
    if start < data.len() {
        pieces.push(&data[start..]);
    }
    pieces
}

/// What the server calls a piece of input that came in several writes, so nothing gets between them.
pub fn phase(index: usize, count: usize) -> Option<&'static str> {
    match index {
        _ if count <= 1 => None,
        0 => Some("start"),
        _ if index + 1 == count => Some("end"),
        _ => Some("continue"),
    }
}

pub fn is_paste(data: &str) -> bool {
    data.starts_with(PASTE_START) && data.ends_with(PASTE_END)
}

/// Whether it is a Ctrl+C or Ctrl+D, which must not wait behind a long paste.
pub fn is_interrupt(data: &str) -> bool {
    static KITTY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[(?:99|100)(?::[0-9:]*)?;([0-9]+)(?::1)?(?:;[0-9:]*)?u").expect("constant"));
    // The locks count as modifiers there.
    let is_control = |modifiers: &str| modifiers.parse::<u32>().is_ok_and(|modifiers| modifiers.wrapping_sub(1) & !(64 | 128) == 4);
    data.contains(['\x03', '\x04']) || KITTY.captures_iter(data).flatten().any(|found| is_control(&found[1]))
}
