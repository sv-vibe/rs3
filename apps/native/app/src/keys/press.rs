//! One key press as a browser describes it, which is what the rules are written for, and the keys
//! it stands for. Ports `packages/shared/src/keybindingMatching.ts`.
use gpui_kit::{Keystroke, Modifiers};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Press {
    /// What the key types, or its name.
    pub key: String,
    /// The key's place, named after a US keyboard. Empty when it is not known.
    pub code: String,
    pub meta: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// Typed with AltGr, which selects a character rather than a shortcut.
    pub altgr: bool,
}

const SYMBOLS: [(&str, &str); 21] = [
    ("Backquote", "`"), ("Backslash", "\\"), ("BracketLeft", "["), ("BracketRight", "]"), ("Comma", ","), ("Digit0", "0"), ("Digit1", "1"), ("Digit2", "2"), ("Digit3", "3"), ("Digit4", "4"), ("Digit5", "5"),
    ("Digit6", "6"), ("Digit7", "7"), ("Digit8", "8"), ("Digit9", "9"), ("Equal", "="), ("Minus", "-"), ("Period", "."), ("Quote", "'"), ("Semicolon", ";"), ("Slash", "/"),
];

/// What Option and Option+Shift type on each letter of a US Mac keyboard.
const MAC_GLYPHS: [(char, char); 48] = [
    ('å', 'a'), ('´', 'e'), ('ˆ', 'i'), ('˜', 'n'), ('¨', 'u'), ('∫', 'b'), ('ç', 'c'), ('∂', 'd'), ('ƒ', 'f'), ('©', 'g'), ('˙', 'h'), ('∆', 'j'), ('˚', 'k'), ('¬', 'l'), ('µ', 'm'), ('ø', 'o'),
    ('π', 'p'), ('œ', 'q'), ('®', 'r'), ('ß', 's'), ('†', 't'), ('√', 'v'), ('∑', 'w'), ('≈', 'x'), ('¥', 'y'), ('Ω', 'z'), ('Å', 'a'), ('ı', 'b'), ('Ç', 'c'), ('Î', 'd'), ('Ï', 'f'), ('˝', 'g'),
    ('Ó', 'h'), ('Ô', 'j'), ('\u{f8ff}', 'k'), ('Ò', 'l'), ('Â', 'm'), ('Ø', 'o'), ('∏', 'p'), ('Œ', 'q'), ('‰', 'r'), ('Í', 's'), ('ˇ', 't'), ('◊', 'v'), ('„', 'w'), ('˛', 'x'), ('Á', 'y'), ('¸', 'z'),
];

pub fn normalize(key: &str) -> String {
    let key = key.to_lowercase();
    if key == "esc" { "escape".into() } else { key }
}

fn is_letter(key: &str) -> bool {
    matches!(key.as_bytes(), [b'a'..=b'z'])
}

/// `[` and `]` for the braces that Shift types on them.
pub fn bracket(press: &Press) -> Option<&'static str> {
    match press.key.as_str() {
        _ if !press.shift || press.alt => None,
        "{" => Some("["),
        "}" => Some("]"),
        _ => None,
    }
}

impl Press {
    fn place(&self) -> Option<&'static str> {
        SYMBOLS.iter().find(|(code, _)| *code == self.code).map(|(_, symbol)| *symbol)
    }

    /// The letter a key carries on a US keyboard.
    fn letter(&self) -> Option<String> {
        self.code.strip_prefix("Key").filter(|letter| letter.len() == 1).map(str::to_lowercase)
    }

    fn shortcut_key(&self) -> String {
        let typed = normalize(&self.key);
        if is_letter(&typed) {
            return typed;
        }
        let glyph = MAC_GLYPHS.iter().find(|(glyph, _)| self.alt && self.key.chars().eq([*glyph])).map(|(_, letter)| letter.to_string());
        if let Some(letter) = glyph.filter(|letter| self.letter().as_ref() == Some(letter)) {
            return letter;
        }
        // A plus of its own zooms on German, Spanish and Nordic keyboards; Czech types it on the 1.
        if typed == "+" && !self.shift && !self.alt && !self.code.starts_with("Digit") {
            return typed;
        }
        let digit = self.code.strip_prefix("Numpad").filter(|digit| self.key == "Unidentified" && matches!(digit.as_bytes(), [b'0'..=b'9']));
        digit.or(self.place()).map_or(typed, str::to_owned)
    }

    /// French types `.` on Shift+Comma, and Dvorak has comma and period on letter keys.
    fn shifted_punctuation(&self) -> Option<&'static str> {
        if !self.ctrl || !self.shift || self.alt || self.meta {
            return None;
        }
        match (self.code.as_str(), self.key.as_str()) {
            ("Comma", ".") => Some(","),
            (code, "<") if code.starts_with("Key") => Some(","),
            (code, ">") if code.starts_with("Key") => Some("."),
            _ => None,
        }
    }

    /// Every key of a rule that this press can stand for.
    pub fn keys(&self, mac: bool, dotted: bool) -> Vec<String> {
        let is_plain = matches!(self.key.as_bytes(), [c] if c.is_ascii_alphanumeric());
        if self.altgr && !mac && (!self.ctrl && !self.alt || !is_plain) {
            return vec![];
        }
        if let Some(symbol) = self.shifted_punctuation() {
            let typed = (self.key != ".").then(|| self.key.clone());
            return [symbol.to_owned()].into_iter().chain(typed).collect();
        }
        let typed = normalize(&self.key);
        let mut keys = vec![typed.clone()];
        if dotted && typed == "i\u{307}" {
            keys.push("i".into());
        }
        keys.extend(bracket(self).map(str::to_owned));
        let shortcut = self.shortcut_key();
        // Latin keyboards that type a symbol on a letter key have the letter elsewhere; others have
        // no other way to it.
        let is_latin_symbol = matches!((self.code.as_str(), typed.as_str()), ("KeyQ", "'") | ("KeyW", ",") | ("KeyE", ".") | ("KeyZ", ";") | ("KeyM", ","));
        let types = self.key.encode_utf16().count() == 1 && !is_latin_symbol || self.key == "Dead";
        if types && !is_letter(&shortcut) {
            keys.extend(self.letter());
        }
        keys.push(shortcut);
        keys
    }
}

/// The digit row of keyboards that differ from the US one: what its keys type from 1 to 0, alone and
/// with Shift. GPUI does not say which key was pressed, only what it types.
const DIGIT_ROWS: [(&str, &str, &str); 11] = [
    ("French", "&é\"'(-è_çà", "1234567890"),
    ("Belgian", "&é\"'(§è!çà", "1234567890"),
    ("Czech", "+ěščřžýáíé", "1234567890"),
    ("Slovak", "+ľščťžýáíé", "1234567890"),
    ("German", "1234567890", "!\"§$%&/()="),
    ("Austrian", "1234567890", "!\"§$%&/()="),
    ("Spanish", "1234567890", "!\"·$%&/()="),
    ("Italian", "1234567890", "!\"£$%&/()="),
    ("Portuguese", "1234567890", "!\"#$%&/()="),
    ("English (UK", "1234567890", "!\"£$%^&*()"),
    ("United Kingdom", "1234567890", "!\"£$%^&*()"),
];
const US_DIGITS: (&str, &str) = ("1234567890", "!@#$%^&*()");
/// The US keys besides digits whose symbol changes with Shift.
const US_SHIFTED: [(char, &str); 11] = [('~', "Backquote"), ('_', "Minus"), ('+', "Equal"), ('{', "BracketLeft"), ('}', "BracketRight"), ('|', "Backslash"), (':', "Semicolon"), ('"', "Quote"), ('<', "Comma"), ('>', "Period"), ('?', "Slash")];

/// Reads a key press of GPUI's. It drops Shift where that chose a symbol, so `held` says what is
/// really held; `types` says the platform means a character, as with AltGr on Windows. `layout` is
/// the keyboard's name.
pub fn read(stroke: &Keystroke, held: Modifiers, types: bool, layout: &str) -> Press {
    let Modifiers { control, alt, platform, shift, .. } = stroke.modifiers;
    let mut press = Press { meta: platform, ctrl: control, shift: shift || held.shift, alt, altgr: types, ..Default::default() };
    let typed = stroke.key_char.as_deref().filter(|typed| typed.chars().count() == 1);
    let mut letters = stroke.key.chars();
    let (Some(key), None) = (letters.next(), letters.next()) else {
        press.key = match stroke.key.as_str() {
            "space" => " ".into(),
            "up" => "ArrowUp".into(),
            "down" => "ArrowDown".into(),
            "left" => "ArrowLeft".into(),
            "right" => "ArrowRight".into(),
            // Characters that no US key types arrive by their X11 name.
            name => typed.filter(|typed| !typed.is_ascii()).unwrap_or(name).to_owned(),
        };
        press.code = digit(&press.key, layout).unwrap_or_default();
        return press;
    };
    // GPUI names the key by its US letter or symbol where a layout types something else on it.
    let other = typed.filter(|typed| !typed.is_ascii() && typed.to_lowercase() != stroke.key.to_lowercase());
    press.key = if types { typed.unwrap_or(&stroke.key) } else { other.unwrap_or(&stroke.key) }.to_owned();
    if other.is_some() && !types {
        let symbol = |key: char| SYMBOLS.iter().find(|(_, symbol)| symbol.chars().eq([key])).map(|(code, _)| *code);
        let shifted = |key: char| US_SHIFTED.iter().find(|(shifted, _)| *shifted == key).map(|(_, code)| *code);
        press.code = if key.is_ascii_alphabetic() { format!("Key{}", key.to_ascii_uppercase()) } else { symbol(key).or(shifted(key)).unwrap_or_default().to_owned() };
    } else if !key.is_ascii_alphabetic() {
        press.code = digit(&press.key, layout).or_else(|| US_SHIFTED.iter().find(|(shifted, _)| press.shift && *shifted == key).map(|(_, code)| (*code).to_owned())).unwrap_or_default();
    }
    press
}

fn digit(key: &str, layout: &str) -> Option<String> {
    let (alone, shifted) = DIGIT_ROWS.iter().find(|(name, ..)| layout.starts_with(name)).map_or(US_DIGITS, |(_, alone, shifted)| (alone, shifted));
    let at = |row: &str| row.chars().position(|c| key.chars().eq([c]));
    at(alone).or_else(|| at(shifted)).map(|at| format!("Digit{}", (at + 1) % 10))
}

/// Whether the press writes a character rather than asking for something.
pub fn is_text(press: &Press) -> bool {
    let is_one = press.key.chars().count() == 1 || press.key.starts_with("dead");
    is_one && (press.altgr || !(press.ctrl || press.meta || press.alt))
}
