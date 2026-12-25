//! Project initials, following packages/shared/src/projectMonogram.ts.
use icu_normalizer::ComposingNormalizerBorrowed;
use regex::Regex;
use std::sync::LazyLock;

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\pL\pN][\pL\pN\pM\x{200D}]*").unwrap());
static SINGLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{scx=Han}\p{scx=Hiragana}\p{scx=Katakana}\p{scx=Hangul}]").unwrap());
// Unicode grapheme boundaries split some of these consonant stacks, and
// include the following Thai or Lao sara am in the preceding letter.
static GLYPH: LazyLock<Regex> = LazyLock::new(|| Regex::new(concat!(
    r"(?x)[\pL\pN](?:",
    r"\x{200D}?[\x{94D}\x{9CD}\x{A4D}\x{ACD}\x{B4D}\x{C4D}\x{CCD}\x{11046}\x{1134D}\x{115BF}",
    r"\x{17D2}\x{1039}\x{1B44}\x{1BAB}\x{A9C0}\x{AAF6}\x{11133}\x{11442}\x{11F42}]\x{200D}?\pL",
    r"|\x{D4D}[\x{D15}-\x{D3A}]|(?:\x{DCA}\x{200D}|\x{200D}\x{DCA})[\x{D9A}-\x{DC6}]",
    r"|\x{1A60}[\pM\x{200D}]*[\x{1A20}-\x{1A54}]|\pM)*"
)).unwrap());

pub fn project_monogram(name: &str) -> String {
    let normalizer = ComposingNormalizerBorrowed::new_nfkc();
    let mut normalized = String::new();
    for piece in name.split_inclusive(['ำ', 'ຳ']) {
        let rest = piece.trim_end_matches(['ำ', 'ຳ']);
        normalized.push_str(&normalizer.normalize(rest));
        normalized.push_str(&piece[rest.len()..]);
    }
    let mut words = WORD.find_iter(&normalized);
    let Some(word) = words.next() else { return "PR".into() };
    let glyphs: Vec<_> = GLYPH.find_iter(word.as_str()).map(|m| m.as_str()).collect();
    let mut glyphs = glyphs.into_iter();
    let Some(first) = glyphs.next() else { return "PR".into() };
    let last = words.last();
    let stacked = first.chars().any(|c| matches!(c, '\u{f90}'..='\u{fbc}'))
        || first.chars().filter(|c| !is_mark(*c) && *c != '\u{200D}').count() > 1;
    if SINGLE.is_match(first) || last.is_none() && glyphs.clone().next().is_none() && stacked {
        return first.to_uppercase();
    }
    let digit = glyphs.clone().find(|glyph| glyph.chars().any(char::is_numeric));
    let second = digit.or_else(|| last.and_then(|word| GLYPH.find(word.as_str())).map(|m| m.as_str())).or_else(|| glyphs.last()).unwrap_or(first);
    [first, second].map(|glyph| {
        let upper = glyph.to_uppercase();
        GLYPH.find(&upper).map_or(glyph, |m| m.as_str()).to_owned()
    }).concat()
}

fn is_mark(c: char) -> bool {
    use unicode_properties::{GeneralCategory::*, UnicodeGeneralCategory};
    matches!(c.general_category(), NonspacingMark | SpacingMark | EnclosingMark)
}
