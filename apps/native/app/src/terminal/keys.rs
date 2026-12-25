//! GPUI names a key by the character it types; the engine wants the physical key.
use gpui_kit::{Keystroke, Modifiers as Held};
use rs3_ghostty::{Key, Modifiers, Press};

/// Keys that type a symbol on a US keyboard: without Shift, with it, and their physical names.
const SYMBOLS: [(char, char, &str); 21] = [
    ('`', '~', "Backquote"), ('1', '!', "Digit1"), ('2', '@', "Digit2"), ('3', '#', "Digit3"), ('4', '$', "Digit4"), ('5', '%', "Digit5"), ('6', '^', "Digit6"),
    ('7', '&', "Digit7"), ('8', '*', "Digit8"), ('9', '(', "Digit9"), ('0', ')', "Digit0"), ('-', '_', "Minus"), ('=', '+', "Equal"), ('[', '{', "BracketLeft"),
    (']', '}', "BracketRight"), ('\\', '|', "Backslash"), (';', ':', "Semicolon"), ('\'', '"', "Quote"), (',', '<', "Comma"), ('.', '>', "Period"), ('/', '?', "Slash"),
];

const NAMED: [(&str, &str); 23] = [
    ("enter", "Enter"), ("tab", "Tab"), ("escape", "Escape"), ("backspace", "Backspace"), ("delete", "Delete"), ("insert", "Insert"), ("up", "ArrowUp"), ("down", "ArrowDown"),
    ("left", "ArrowLeft"), ("right", "ArrowRight"), ("home", "Home"), ("end", "End"), ("pageup", "PageUp"), ("pagedown", "PageDown"), ("space", "Space"), ("menu", "ContextMenu"),
    ("add", "NumpadAdd"), ("subtract", "NumpadSubtract"), ("multiply", "NumpadMultiply"), ("divide", "NumpadDivide"), ("decimal", "NumpadDecimal"), ("begin", "NumpadBegin"), ("equal", "NumpadEqual"),
];

pub fn modifiers(held: Held) -> Modifiers {
    Modifiers { shift: held.shift, control: held.control, alt: held.alt, platform: held.platform }
}

/// The physical key, what it types alone, and whether this character needs Shift.
fn physical(key: &str) -> (String, Option<char>, bool) {
    if let Some((_, code)) = NAMED.iter().find(|(name, _)| *name == key) {
        return ((*code).into(), (key == "space").then_some(' '), false);
    }
    let mut characters = key.chars();
    match (characters.next(), characters.next()) {
        (Some(letter), None) if letter.is_ascii_alphabetic() => (format!("Key{}", letter.to_ascii_uppercase()), Some(letter.to_ascii_lowercase()), false),
        (Some(symbol), None) => match SYMBOLS.iter().find(|(plain, shifted, _)| *plain == symbol || *shifted == symbol) {
            Some((plain, shifted, code)) => ((*code).into(), Some(*plain), *shifted == symbol),
            None => ("Unidentified".into(), Some(symbol), false),
        },
        (Some('f'), Some(_)) if key[1..].parse::<u8>().is_ok_and(|number| (1..=25).contains(&number)) => (key.to_uppercase(), None, false),
        _ => ("Unidentified".into(), None, false),
    }
}

/// Lets `read` have the key as the engine takes it.
pub fn with<R>(keystroke: &Keystroke, press: Press, read: impl FnOnce(&Key) -> R) -> R {
    let (code, plain, needs_shift) = physical(&keystroke.key);
    let mut held = modifiers(keystroke.modifiers);
    // GPUI leaves Shift out where the character already tells of it.
    held.shift |= needs_shift;
    let typed = keystroke.key_char.as_ref().and_then(|text| text.chars().next()).filter(|character| !character.is_control());
    let alone = plain.map(|plain| if !held.shift { plain } else { SYMBOLS.iter().find(|(symbol, ..)| *symbol == plain).map_or(plain.to_ascii_uppercase(), |(_, shifted, _)| *shifted) });
    read(&Key { press, code: &code, text: typed.or(alone), plain, modifiers: held })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rs3_ghostty::{Colors, Rgb, Terminal};

    #[test]
    fn keys_reach_the_program_as_a_terminal_sends_them() {
        let colors = Colors { foreground: Rgb::default(), background: Rgb::default(), cursor: Rgb::default(), palette: [Rgb::default(); 16] };
        let mut terminal = Terminal::new(80, 24, &colors);
        let mut sent = |key: &'static str| {
            let keystroke = Keystroke::parse(key).unwrap();
            let bytes = with(&keystroke, Press::Down, |key| terminal.encode_key(key));
            String::from_utf8(bytes).unwrap()
        };
        let expected = [
            ("ctrl-c", "\x03"), ("ctrl-[", "\x1b"), ("ctrl-space", "\0"), ("alt-b", "\x1bb"), ("alt-shift-b", "\x1bB"), ("alt-?", "\x1b?"), ("enter", "\r"), ("shift-tab", "\x1b[Z"),
            ("backspace", "\x7f"), ("up", "\x1b[A"), ("ctrl-right", "\x1b[1;5C"), ("f5", "\x1b[15~"), ("shift-f1", "\x1b[1;2P"), ("delete", "\x1b[3~"), ("pageup", "\x1b[5~"), ("ctrl-/", "\x1f"),
        ];
        for (key, bytes) in expected {
            assert_eq!(sent(key), bytes, "{key}");
        }
        terminal.write(b"\x1b[>1u");
        let mut sent = |key: &'static str| with(&Keystroke::parse(key).unwrap(), Press::Down, |key| terminal.encode_key(key));
        assert_eq!(sent("ctrl-shift-a"), b"\x1b[97;6u");
        assert_eq!(sent("escape"), b"\x1b[27u");
        assert_eq!(sent("ctrl-?"), b"\x1b[47;6u");
    }
}
