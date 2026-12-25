//! Text cut inside a character. The server counts text in UTF-16 units and can send one half of an
//! emoji at the end of a chunk and the other at the start of the next. A Rust string holds neither,
//! so a half becomes a private-use character, one UTF-16 unit long like the half itself, until
//! `push_text` joins the two.
use serde::de::DeserializeOwned;
use std::borrow::Cow;

/// Moves D800..DFFF, which no string can hold, to E800..EFFF.
const TO_PRIVATE_USE: u16 = 0x1000;

/// Reads JSON the server sent. Use it instead of `serde_json::from_str`, which refuses the whole
/// value over half a character.
pub fn from_json<T: DeserializeOwned>(json: &str) -> serde_json::Result<T> {
    serde_json::from_str(&readable_json(json))
}

/// The same JSON without lone halves.
pub fn readable_json(json: &str) -> Cow<'_, str> {
    let bytes = json.as_bytes();
    let mut changes = Vec::new();
    let mut from = 0;
    while let Some(found) = json[from..].find("\\u") {
        let at = from + found;
        from = at + 2;
        let slashes = bytes[..at].iter().rev().take_while(|byte| **byte == b'\\').count();
        if slashes % 2 == 1 {
            continue;
        }
        let Some(unit) = escaped_unit(bytes, at) else { continue };
        match unit {
            0xD800..0xDC00 if escaped_unit(bytes, at + 6).is_some_and(|next| (0xDC00..0xE000).contains(&next)) => {
                from = at + 12;
            }
            0xD800..0xE000 => changes.push((at + 2, unit + TO_PRIVATE_USE)),
            _ => {}
        }
    }
    if changes.is_empty() {
        return json.into();
    }
    let mut out = json.to_owned();
    for (at, unit) in changes {
        out.replace_range(at..at + 4, &format!("{unit:04x}"));
    }
    out.into()
}

fn escaped_unit(json: &[u8], at: usize) -> Option<u16> {
    let digits = json.get(at..at + 6)?.strip_prefix(b"\\u")?;
    u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
}

/// Appends streamed text. Use it instead of `push_str`: the chunk can complete the last character.
pub fn push_text(text: &mut String, chunk: &str) {
    let half = |c: Option<char>| u16::try_from(u32::from(c?)).ok()?.checked_sub(TO_PRIVATE_USE);
    let halves = half(text.chars().next_back()).zip(half(chunk.chars().next()));
    let joined = halves.and_then(|(high, low)| char::decode_utf16([high, low]).next()?.ok()).filter(|c| c.len_utf16() == 2);
    match joined {
        Some(c) => {
            text.pop();
            text.push(c);
            text.push_str(&chunk[chunk.chars().next().map_or(0, char::len_utf8)..]);
        }
        None => text.push_str(chunk),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_keep_their_length_and_join() {
        let read = |json: &str| from_json::<String>(json).unwrap();
        let mut text = read(r#""One \ud83c""#);
        assert_eq!(crate::utf16_len(&text), 5);
        push_text(&mut text, &read(r#""\udf89 two \uD83D""#));
        assert_eq!(crate::utf16_len(&text), 12);
        push_text(&mut text, &read(r#""\udc4d three""#));
        assert_eq!(text, "One 🎉 two 👍 three");

        // Neither a pair, nor a written-out escape, nor text that only looks like one is touched.
        assert_eq!(read(r#""\ud83c\udf89 \\ud83c \"\u00e9""#), "🎉 \\ud83c \"é");
    }
}
