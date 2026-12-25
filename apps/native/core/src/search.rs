//! How well names match what is typed, and in which order they are listed. Ports
//! `packages/shared/src/paletteSearch.ts`; `search/cases.json` holds what that answers to generated
//! input. `rank_threads` searches a list of threads, `rank` several groups of anything.
//! Its letter masks only save time there and are left out.
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use regex::Regex;
use std::{cell::OnceCell, cmp::Ordering, collections::HashMap, ops::Range, sync::LazyLock};
use unicode_properties::{GeneralCategory as Category, UnicodeGeneralCategory as _};

pub const THREAD_LIMIT: usize = 20;
pub const MESSAGE_LIMIT: usize = 10;
/// Rows of every other group when threads match too.
pub const SECONDARY_LIMIT: usize = 3;

const WHOLE_WORD: f64 = 1.;
const WHOLE_NAME: f64 = 1.5;
const MID_WORD: f64 = 0.3;
const TYPO: f64 = 0.45;
const JOINED_WORDS: f64 = 0.6;
const FILLER: [&str; 10] = ["a", "an", "and", "for", "in", "of", "on", "the", "to", "with"];
const DAY: f64 = 24. * 60. * 60. * 1000.;

fn is_letter(c: char) -> bool {
    use Category::*;
    c.is_ascii_alphabetic() || !c.is_ascii() && matches!(c.general_category(), UppercaseLetter | LowercaseLetter | TitlecaseLetter | ModifierLetter | OtherLetter)
}

fn is_digit(c: char) -> bool {
    use Category::*;
    c.is_ascii_digit() || !c.is_ascii() && matches!(c.general_category(), DecimalNumber | LetterNumber | OtherNumber)
}

fn is_word(c: char) -> bool {
    is_letter(c) || is_digit(c)
}

fn is_mark(c: char) -> bool {
    use Category::*;
    !c.is_ascii() && matches!(c.general_category(), NonspacingMark | SpacingMark | EnclosingMark)
}

fn is_symbol(c: char) -> bool {
    !c.is_ascii() && c.general_category() == Category::OtherSymbol
}

/// A vowel sign or accent. Variation selectors follow emoji, not letters.
fn is_letter_mark(c: char) -> bool {
    !matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}') && !c.is_ascii() && matches!(c.general_category(), Category::NonspacingMark | Category::SpacingMark)
}

fn is_accent(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{fe20}'..='\u{fe2f}')
}

fn is_voicing(c: char) -> bool {
    matches!(c, '\u{3099}' | '\u{309a}')
}

/// Chinese and Japanese text has no spaces, so each character starts a word.
fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

fn is_spaceless(c: char) -> bool {
    matches!(c, '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}')
}

fn composes(letter: char, mark: char) -> bool {
    let pair: String = [letter, mark].iter().collect();
    ComposingNormalizerBorrowed::new_nfc().normalize(&pair).chars().count() == 1
}

/// Case and accents dropped, one character for one, so places in the text stay true. A letter that
/// folds to several stays as it is.
fn fold_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut folded = String::new();
    let whole = c.to_string();
    for part in DecomposingNormalizerBorrowed::new_nfkd().normalize(&whole).chars().filter(|c| !is_mark(*c)) {
        folded.extend(part.to_lowercase());
    }
    let mut parts = folded.chars();
    let one = match (parts.next(), parts.next()) {
        (Some(one), None) => one,
        _ => c,
    };
    match one {
        'ς' => 'σ',
        '‘' | '’' => '\'',
        'ł' => 'l',
        'ø' => 'o',
        'đ' | 'ð' => 'd',
        'ħ' => 'h',
        'ı' => 'i',
        one => {
            let mut lower = one.to_lowercase();
            lower.next().filter(|_| lower.next().is_none()).unwrap_or(one)
        }
    }
}

fn is_word_start(before: Option<char>, previous: Option<char>, c: char, next: Option<char>) -> bool {
    if !is_word(c) && !is_symbol(c) {
        return false;
    }
    let Some(last) = previous else { return true };
    if matches!(last, '\'' | '’') && before.is_some_and(is_word) {
        return false;
    }
    let continues = is_word(last) || is_letter_mark(last) && is_word(c) && !is_spaceless(c);
    let (lower, upper) = (|c: char| c.general_category() == Category::LowercaseLetter, |c: char| c.general_category() == Category::UppercaseLetter);
    !continues || lower(last) && upper(c) || upper(last) && upper(c) && next.is_some_and(lower) || is_digit(last) != is_digit(c) || is_cjk(c)
}

fn skip_accents(text: &[char], mut at: usize) -> usize {
    while text.get(at).is_some_and(|c| is_accent(*c)) {
        at += 1;
    }
    at
}

/// Whether a vowel sign or a joiner carries the word on at `end`.
fn marks_continue(text: &[char], end: usize) -> bool {
    text.get(end).is_some_and(|c| is_letter_mark(*c) && !is_accent(*c) || matches!(c, '\u{200c}' | '\u{200d}') && text.get(end + 1).is_some_and(|c| is_word(*c)))
}

/// A name prepared for matching.
#[derive(Clone, Debug, Default)]
pub struct Field {
    text: Vec<char>,
    starts: Vec<bool>,
    accented: bool,
    /// Which of a-z and 0-9 it holds, to skip most names at once.
    letters: u64,
}

fn letters(text: &[char]) -> u64 {
    text.iter().fold(0, |held, c| held | match c {
        'a'..='z' => 1 << (*c as u32 - 'a' as u32),
        '0'..='9' => 1 << (26 + *c as u32 - '0' as u32),
        _ => 0,
    })
}

impl Field {
    pub fn new(source: &str) -> Self {
        let source: Vec<char> = source.chars().collect();
        let mut starts = vec![false; source.len()];
        let (mut before, mut previous) = (None, None);
        for (at, c) in source.iter().enumerate() {
            starts[at] = is_word_start(before, previous, *c, source.get(skip_accents(&source, at + 1)).copied());
            if !is_accent(*c) || previous.is_none() {
                (before, previous) = (previous, Some(*c));
            }
        }
        let text: Vec<char> = source.iter().map(|c| fold_char(*c)).collect();
        Self { starts, accented: source.iter().any(|c| is_accent(*c) || is_voicing(*c)), letters: letters(&text), text }
    }

    fn next(&self, at: usize) -> usize {
        if self.accented { skip_accents(&self.text, at + 1) } else { at + 1 }
    }

    fn word_end(&self, at: usize) -> usize {
        let mut end = self.next(at);
        while end < self.text.len() && !self.starts[end] && is_word(self.text[end]) {
            end = self.next(end);
        }
        end
    }

    /// Whether a match that ends here ends a word.
    fn ends_word(&self, end: usize) -> bool {
        end >= self.text.len() || !marks_continue(&self.text, end) && (self.starts[end] || !is_word(self.text[end]))
    }
}

/// Where `word` ends when it is at `at`, reading through separate accents it does not hold.
fn word_end_at(text: &[char], word: &[char], at: usize) -> Option<usize> {
    let (mut end, mut after_letter) = (at, false);
    for (index, c) in word.iter().enumerate() {
        while after_letter && text.get(end).is_some_and(|found| found != c && is_accent(*found)) {
            end += 1;
        }
        if text.get(end) != Some(c) {
            return None;
        }
        if !is_accent(*c) {
            after_letter = is_word(*c);
        }
        end += 1;
        if text.get(end).is_some_and(|mark| is_voicing(*mark) && word.get(index + 1) != Some(mark) && composes(*c, *mark)) {
            end += 1;
        }
    }
    Some(if after_letter { skip_accents(text, end) } else { end })
}

fn places(text: &[char], first: char) -> impl Iterator<Item = usize> {
    text.iter().enumerate().filter(move |(_, c)| **c == first).map(|(at, _)| at)
}

struct Token {
    text: Vec<char>,
    letters: u64,
    has_letter: bool,
    /// Opens with punctuation, such as `.ts`, so it brings its own boundary.
    own_boundary: bool,
    is_filler: bool,
}

/// What is typed, folded and split. Double quotes around all of it ask for the words as typed.
pub struct Query {
    pub text: String,
    chars: Vec<char>,
    tokens: Vec<Token>,
    exact: bool,
    filler_optional: bool,
    /// Too short to match the start of a keyword.
    is_short: bool,
}

const QUOTES: [char; 7] = ['"', '\'', '`', '“', '”', '‘', '’'];

pub(crate) fn fold_words(text: &str) -> String {
    let composed = ComposingNormalizerBorrowed::new_nfc().normalize(text);
    composed.chars().map(fold_char).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn unwrap(query: &str) -> &str {
    query.trim_matches(|c: char| c.is_whitespace() || QUOTES.contains(&c))
}

fn is_exact(query: &str) -> bool {
    let double = |c: char| matches!(c, '"' | '“' | '”');
    let query = query.trim();
    query.encode_utf16().count() > 2 && query.starts_with(double) && query.ends_with(double)
}

impl Query {
    pub fn new(typed: &str) -> Self {
        Self::folded(&fold_words(unwrap(typed)), is_exact(typed))
    }

    fn folded(words: &str, exact: bool) -> Self {
        let exact = exact && !words.is_empty();
        let tokens: Vec<Token> = words
            .split(' ')
            .filter(|word| !word.is_empty())
            .map(|word| {
                let text: Vec<char> = word.chars().collect();
                Token { letters: letters(&text), has_letter: text.iter().any(|c| is_letter(*c)), own_boundary: !is_word(text[0]) && !is_symbol(text[0]), is_filler: FILLER.contains(&word), text }
            })
            .collect();
        let meaningful: Vec<usize> = tokens.iter().filter(|token| !token.is_filler).map(|token| token.text.len()).collect();
        let length = if meaningful.is_empty() { words.chars().count() } else { meaningful.iter().sum::<usize>() + meaningful.len() - 1 };
        Self { text: if exact { format!("\"{words}\"") } else { words.into() }, chars: words.chars().collect(), tokens, exact, filler_optional: !meaningful.is_empty(), is_short: length < 4 }
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    fn words(&self) -> String {
        self.chars.iter().collect()
    }
}

type Ranges = Vec<Range<usize>>;

/// One substitution, insertion, deletion or swap of neighbours; with `swap_only`, only a swap.
fn within_one_edit(left: &[char], right: &[char], swap_only: bool) -> bool {
    if if swap_only { left.len() != right.len() } else { left.len().abs_diff(right.len()) > 1 } {
        return false;
    }
    let same = left.iter().zip(right).take_while(|(left, right)| left == right).count();
    let (left, right) = (&left[same..], &right[same..]);
    if left.is_empty() && right.is_empty() {
        return !swap_only;
    }
    let swapped = left.len() == right.len() && left.len() > 1 && left[0] == right[1] && left[1] == right[0] && left[2..] == right[2..];
    swapped
        || !swap_only
            && match left.len().cmp(&right.len()) {
                Ordering::Equal => left[1..] == right[1..],
                Ordering::Greater => left[1..] == *right,
                Ordering::Less => *left == right[1..],
            }
}

/// People rarely mistype the first letter, so a typo keeps it or swaps it with the second.
fn match_typo(field: &Field, token: &Token) -> Option<Ranges> {
    let (word, short) = (&token.text, token.text.len() <= 4);
    // The letters without anything that is folded into them, and where each ends in the name.
    let (mut text, mut at, mut ends) = (Vec::new(), vec![0; field.text.len()], Vec::new());
    let mut index = 0;
    while index < field.text.len() {
        at[index] = text.len();
        text.push(field.text[index]);
        index = field.next(index);
        if field.accented && field.text.get(index).is_some_and(|mark| is_voicing(*mark) && composes(text[text.len() - 1], *mark)) {
            index += 1;
        }
        ends.push(index);
    }
    for start in (0..field.text.len()).filter(|start| field.starts[*start]) {
        let (first, from) = (field.text[start], at[start]);
        if first != word[0] && (word.len() <= 3 || first != word[1] || text.get(from + 1) != Some(&word[0])) {
            continue;
        }
        let run = 1 + text[from + 1..].iter().take_while(|c| is_word(**c)).count();
        // The same length first, so "githbu" marks all of "GitHub".
        for (length, swap_only) in [(word.len(), short), (word.len() - 1, false), (word.len() + 1, false)] {
            let fits = length <= run && !(short && length < word.len());
            if fits && within_one_edit(word, &text[from..from + length], swap_only) {
                return Some(vec![start..ends[from + length - 1]]);
            }
        }
    }
    None
}

/// Words typed together: "vscode" for "VS Code". Short words before a short start are noise ("inth"
/// in "in thread"), except at the start of the name.
fn match_joined(field: &Field, token: &Token) -> Option<Ranges> {
    let (text, word) = (&field.text, &token.text);
    let plain = |range: &Range<usize>| if field.accented { text[range.clone()].iter().filter(|c| !is_accent(**c)).count() } else { range.len() };
    let prefix_end = |at: usize, end: usize, rest: &[char]| -> Option<usize> {
        if rest.len() > end.saturating_sub(at) {
            None
        } else if field.accented {
            word_end_at(text, rest, at).filter(|found| *found <= end)
        } else {
            text[at..].starts_with(rest).then_some(at + rest.len())
        }
    };
    let first_start = field.starts.iter().position(|starts| *starts);
    for start in places(text, word[0]).filter(|start| field.starts[*start]) {
        let mut runs: Ranges = Vec::new();
        let (mut at, mut rest) = (start, &word[..]);
        while !rest.is_empty() && at < text.len() && text[at] == rest[0] {
            let end = field.word_end(at);
            if let Some(matched) = prefix_end(at, end, rest) {
                if !runs.is_empty() {
                    runs.push(at..matched);
                    rest = &[];
                }
                break;
            }
            let bare: Vec<char> = text[at..end].iter().copied().filter(|c| !field.accented || !is_accent(*c)).collect();
            if !rest.starts_with(&bare) {
                break;
            }
            runs.push(at..end);
            rest = &rest[bare.len()..];
            at = end;
            if text.get(at) == Some(&'\'') && at + 1 < text.len() && prefix_end(at + 1, field.word_end(at + 1), rest).is_some() {
                at += 1;
            } else {
                while at < text.len() && !field.starts[at] {
                    at += 1;
                }
            }
        }
        let Some(last) = runs.last().filter(|_| rest.is_empty() && runs.len() > 1) else { continue };
        let qualifies = last.end == field.word_end(last.start) || plain(last) >= 3 || Some(start) == first_start || runs[..runs.len() - 1].iter().all(|run| plain(run) >= 3);
        if qualifies {
            return Some(runs);
        }
    }
    None
}

/// The best match of one word in a name: how good, and where.
fn match_token(field: &Field, token: &Token, typos: bool, is_primary: bool, mid_word: bool) -> Option<(f64, Ranges)> {
    let (text, word) = (&field.text, &token.text);
    let missing = token.letters & !field.letters;
    let can_be_typo = typos && word.len() >= 3 && token.has_letter;
    if missing.count_ones() > 1 {
        return None;
    }
    let mut best: Option<(f64, Ranges)> = None;
    if missing == 0 {
        for start in places(text, word[0]) {
            let end = if field.accented { word_end_at(text, word, start) } else { text[start..].starts_with(word).then_some(start + word.len()) };
            let Some(end) = end else { continue };
            if field.starts[start] || token.own_boundary {
                if field.ends_word(end) {
                    return Some((WHOLE_WORD, vec![start..end]));
                }
                let (mut at, mut run) = (end, word.len());
                while at < text.len() && (is_word(text[at]) || marks_continue(text, at)) {
                    at = field.next(at);
                    run += 1;
                }
                let score = 0.7 + (0.2 * word.len() as f64) / run as f64;
                if best.as_ref().is_none_or(|(found, _)| score > *found) {
                    best = Some((score, vec![start..end]));
                }
            } else if mid_word && word.len() >= 4 && best.is_none() {
                best = Some((MID_WORD, vec![start..end]));
            }
        }
        let is_weak = best.as_ref().is_none_or(|(score, _)| *score <= MID_WORD);
        // Joined words are exact, so they count without the typo pass.
        if is_weak
            && is_primary
            && word.len() >= 2
            && let Some(runs) = match_joined(field, token)
        {
            return Some((JOINED_WORDS, runs));
        }
        if !is_weak || !can_be_typo {
            return best;
        }
    }
    if can_be_typo && let Some(found) = match_typo(field, token) {
        return Some((TYPO, found));
    }
    best
}

/// A name with how much a match in it counts.
#[derive(Clone, Debug)]
struct Weighted {
    value: String,
    field: Field,
    weight: f64,
    /// Only whole words count, as for a short query against keywords.
    whole_words: bool,
    /// Only the start of a word counts, without typos: nobody sees why a hidden keyword matched.
    keyword: bool,
    /// Where a thread lives. It helps a match but does not make it a strong one.
    context: bool,
    /// Four letters or more may match inside a word.
    mid_word: bool,
}

impl Weighted {
    fn new(value: &str, weight: f64) -> Self {
        Self { value: value.into(), field: Field::new(value), weight, whole_words: false, keyword: false, context: false, mid_word: false }
    }
}

struct Fields {
    quality: f64,
    whole_words: bool,
    strong: bool,
    context_only: bool,
    ranges: Ranges,
}

fn merge(mut ranges: Ranges) -> Ranges {
    ranges.sort_by_key(|range| range.start);
    let mut merged: Ranges = Vec::new();
    for range in ranges {
        match merged.last_mut().filter(|last| range.start <= last.end) {
            Some(last) => last.end = last.end.max(range.end),
            None => merged.push(range),
        }
    }
    merged
}

fn find_phrases(field: &Field, query: &Query) -> impl Iterator<Item = Range<usize>> {
    let text = &field.text;
    let first = &query.tokens[0];
    places(text, first.text[0]).filter(|start| field.starts[*start] || first.own_boundary).filter_map(|start| {
        let mut end = word_end_at(text, &first.text, start)?;
        for token in &query.tokens[1..] {
            let separator = skip_accents(text, end);
            let next = separator + text[separator..].iter().take_while(|c| c.is_whitespace()).count();
            end = if next > separator { word_end_at(text, &token.text, next)? } else { return None };
        }
        end = skip_accents(text, end);
        field.ends_word(end).then_some(start..end)
    })
}

fn match_phrase(query: &Query, fields: &[Weighted]) -> Option<Fields> {
    let (mut best, mut context_only, mut primary) = (0f64, true, None);
    for (place, weighted) in fields.iter().enumerate() {
        let Some(range) = find_phrases(&weighted.field, query).next() else { continue };
        best = best.max(weighted.weight);
        context_only &= weighted.context;
        if place == 0 {
            primary = Some(range);
        }
    }
    let bonus = match &primary {
        Some(range) if *range == (0..fields[0].field.text.len()) => WHOLE_NAME - WHOLE_WORD,
        Some(_) if query.tokens.len() > 1 => 0.25,
        _ => 0.,
    };
    (best > 0.).then(|| Fields { quality: best + bonus, whole_words: best >= WHOLE_WORD, strong: true, context_only, ranges: primary.into_iter().collect() })
}

/// Every word of the query must match some name.
fn match_fields(query: &Query, fields: &[Weighted], typos: bool) -> Option<Fields> {
    if query.is_empty() {
        return None;
    }
    if query.exact {
        return match_phrase(query, fields);
    }
    let primary = fields.first().filter(|first| !first.value.is_empty());
    let (mut total, mut counted) = (0., 0);
    let (mut whole_words, mut strong, mut context_only) = (true, true, true);
    let mut ranges: Ranges = Vec::new();
    for token in &query.tokens {
        let (mut best, mut at_start, mut in_content, mut shown) = (0f64, false, false, None);
        for (place, weighted) in fields.iter().enumerate().filter(|(_, weighted)| !weighted.value.is_empty()) {
            if place > 0 && best >= weighted.weight && at_start {
                continue;
            }
            let is_primary = primary.is_some_and(|primary| primary.value == weighted.value);
            let Some((score, found)) = match_token(&weighted.field, token, typos && !weighted.keyword, is_primary, weighted.mid_word) else { continue };
            if score < if weighted.whole_words { WHOLE_WORD } else if weighted.keyword { 0.7 } else { 0. } {
                continue;
            }
            if is_primary {
                shown = Some(found);
            }
            if !weighted.context {
                in_content = true;
                at_start |= score >= 0.7;
            }
            best = best.max(score * weighted.weight);
        }
        let is_optional = query.filler_optional && token.is_filler;
        if best == 0. {
            if is_optional {
                continue;
            }
            return None;
        }
        strong &= at_start;
        context_only &= !in_content || is_optional;
        ranges.extend(shown.into_iter().flatten());
        total += best;
        counted += 1;
        whole_words &= if token.is_filler { query.filler_optional } else { token.text.len() >= 3 && best >= WHOLE_WORD };
    }
    let mut quality = total / f64::from(counted);
    if let Some(Field { text, accented, .. }) = primary.map(|primary| &primary.field) {
        let whole = if *accented { word_end_at(text, &query.chars, 0) == Some(text.len()) } else { *text == query.chars };
        let holds = |start: usize| if *accented { word_end_at(text, &query.chars, start).is_some() } else { text[start..].starts_with(&query.chars) };
        if whole {
            quality += WHOLE_NAME - WHOLE_WORD;
        } else if query.tokens.len() > 1 && places(text, query.chars[0]).any(holds) {
            quality += 0.25;
        }
    }
    Some(Fields { quality, whole_words, strong, context_only, ranges: merge(ranges) })
}

/// Why a row is listed when its title does not show it.
#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub label: &'static str,
    pub text: String,
    /// In characters of `text`.
    pub ranges: Ranges,
}

#[derive(Clone, Debug, Default)]
pub struct Match {
    pub score: f64,
    pub quality: f64,
    whole_words: Option<bool>,
    pub strong: bool,
    pub ranges: Ranges,
    pub group_quality: Option<f64>,
    picked_at: Option<f64>,
    picked_exactly: bool,
    linked: Option<Hint>,
    /// Only the project's or environment's name matched, which says nothing about one thread.
    pub context_only: bool,
    settled: bool,
    used: f64,
    by_reference: bool,
}

/// Commands, projects and settings: the first term is the name, the others are hidden keywords.
pub struct Terms(OnceCell<(Vec<Weighted>, Vec<Weighted>)>, Vec<String>);

impl Terms {
    pub fn new(terms: Vec<String>) -> Self {
        Self(OnceCell::new(), terms)
    }

    pub fn score(&self, query: &Query, typos: bool) -> Option<Match> {
        let (long, short) = self.0.get_or_init(|| {
            let long: Vec<Weighted> = self.1.iter().enumerate().map(|(place, term)| Weighted { keyword: place > 0, ..Weighted::new(term, if place == 0 { 1. } else { 0.6 }) }).collect();
            // A keyword typed in full, such as "pr", is meant.
            let short = long.iter().map(|weighted| Weighted { weight: if weighted.keyword { 0.8 } else { 1. }, whole_words: weighted.keyword, ..weighted.clone() }).collect();
            (long, short)
        });
        let found = match_fields(query, if query.is_short { short } else { long }, typos)?;
        // A match in keywords alone must not lift its group over a name that matches.
        let group_quality = found.ranges.is_empty().then(|| found.quality.min(0.65));
        Some(Match { score: found.quality, quality: found.quality, strong: found.strong, group_quality, ranges: found.ranges, ..Default::default() })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Pick {
    pub query: String,
    pub at: f64,
}

/// How often and when the user opened a thread, on any device.
#[derive(Clone, Debug, Default)]
pub struct Opens {
    pub opened_at: f64,
    pub scored_at: Option<f64>,
    pub score: f64,
    pub picks: Vec<Pick>,
}

#[derive(Clone, Debug, Default)]
pub struct PullRequest {
    pub number: i64,
    pub title: Option<String>,
    pub references: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Issue {
    pub key: String,
    pub title: String,
    pub scope: String,
    pub url: String,
}

/// A subject's names, made ready when it is first searched.
#[derive(Clone, Debug, Default)]
pub struct Prepared(OnceCell<Vec<Weighted>>);

/// What a thread is found by.
#[derive(Clone, Debug, Default)]
pub struct Subject {
    pub id: String,
    pub title: String,
    pub branch: Option<String>,
    pub project: Option<String>,
    /// Set only with several environments.
    pub environment: Option<String>,
    pub pull_requests: Vec<PullRequest>,
    pub issues: Vec<Issue>,
    pub activity_at: Option<f64>,
    pub opens: Option<Opens>,
    /// An agent made it, and the user never opened it or wrote in it.
    pub untouched: bool,
    pub settled: bool,
    pub pinned: bool,
    pub prepared: Prepared,
}

fn decay(age: f64) -> f64 {
    2f64.powf(-age.max(0.) / (14. * DAY))
}

/// `query` as the server stores it with a thread that was picked for it.
pub fn picked(query: &str) -> String {
    let mut units = 0;
    let kept: String = fold_words(unwrap(query))
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 32
        })
        .collect();
    kept.trim().into()
}

/// A branch without the prefix the app gives its own worktrees.
fn bare_branch(branch: &str) -> &str {
    let is_hex = |text: &str| text.len() == 8 && text.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    let nested = branch.strip_prefix("rs3/").filter(|rest| rest.starts_with(|c: char| !c.is_whitespace()));
    nested.or_else(|| branch.strip_prefix("rs3-").filter(|rest| is_hex(rest))).unwrap_or(branch)
}

fn cut_prefix(query: &str) -> String {
    static CALLED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:pr|pull request|pull)\s*(#?[0-9])").unwrap());
    let start = CALLED.captures(query).map_or(0, |found| found.get(1).unwrap().start());
    let query = &query[start..];
    let query = query.strip_prefix('#').map_or(query, str::trim_start);
    let is_partial_hex = |text: &str| (1..=8).contains(&text.len()) && text.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    let words = bare_branch(query).split(' ').map(|word| word.strip_prefix("rs3-").filter(|rest| is_partial_hex(rest)).unwrap_or(word));
    words.collect::<Vec<_>>().join(" ")
}

const ITEM_ROUTE: &str = r"/(?:pulls?|pull-requests|issues?|merge_requests)/(?:[0-9]+|[a-z][a-z0-9_]*-[0-9]+)";

/// A link without its scheme and anything past the pull request or issue it names.
fn bare_link(link: &str) -> String {
    static THROUGH_ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"^(.*{ITEM_ROUTE})(?:[/?#]|$)")).unwrap());
    let link = link.to_lowercase();
    let link = link.strip_prefix("https://").or(link.strip_prefix("http://")).unwrap_or(&link);
    let link = link.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/');
    THROUGH_ITEM.captures(link).map_or(link, |found| found.get(1).unwrap().as_str()).to_owned()
}

/// A query that names one pull request or issue.
enum Named {
    Key { key: String, is_issue: Option<bool> },
    Scoped(String),
    Link(String),
}

impl Named {
    fn read(query: &Query) -> Option<Self> {
        static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:(pr|pull request|pull|issue)\s*)?#?\s*([0-9]+)$").unwrap());
        static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9_]*-[0-9]+$").unwrap());
        static SCOPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)+#[0-9]+$").unwrap());
        static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:https?://[^\s/]+|[^\s/]+\.[^\s/]+)/\S+$").unwrap());
        static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("{ITEM_ROUTE}(?:[/?#]|$)")).unwrap());
        let words = query.words();
        let words = words.trim();
        if let Some(found) = NUMBER.captures(words) {
            return Some(Named::Key { key: found[2].into(), is_issue: found.get(1).map(|kind| kind.as_str() == "issue") });
        }
        match () {
            _ if KEY.is_match(words) => Some(Named::Key { key: words.into(), is_issue: Some(true) }),
            _ if SCOPED.is_match(words) && !(LINK.is_match(words) && ITEM.is_match(words)) => Some(Named::Scoped(words.into())),
            _ if LINK.is_match(words) => Some(Named::Link(bare_link(words))),
            _ => None,
        }
    }

    fn names(&self, key: &str, issue: bool, references: &[String]) -> bool {
        match self {
            Named::Key { key: named, is_issue } => named == key && is_issue.is_none_or(|is_issue| is_issue == issue),
            Named::Scoped(named) => references.iter().any(|reference| reference.to_lowercase() == *named),
            Named::Link(named) => references.iter().any(|reference| bare_link(reference) == *named),
        }
    }
}

/// A query prepared for threads.
pub struct ThreadQuery {
    query: Query,
    fields: Query,
    named: Option<Named>,
    picked: String,
}

impl ThreadQuery {
    pub fn new(typed: &str) -> Self {
        let query = Query::new(typed);
        let bare = cut_prefix(&query.words());
        Self { fields: Query::folded(&bare, query.exact), named: Named::read(&query), picked: picked(&query.text), query }
    }

    /// An id, or a link to a pull request. Many hold the same short text, so a long part must match.
    fn is_reference(&self, reference: &str) -> bool {
        let (reference, query) = (reference.to_lowercase(), self.query.words());
        if query.len() < 8 || reference.is_empty() {
            return false;
        }
        if !query.contains(is_digit) {
            return reference.starts_with(&query);
        }
        // A number is never cut short: ".../pull/2288" is not pull request 22889.
        let whole = |text: &str, end: usize| !text[end..].starts_with(is_digit);
        reference.find(&query).is_some_and(|at| whole(&reference, at + query.len())) || query.starts_with(&reference) && whole(&query, reference.len())
    }
}

impl Subject {
    fn fields(&self) -> &[Weighted] {
        self.prepared.0.get_or_init(|| {
            let mut fields = vec![Weighted { mid_word: true, ..Weighted::new(&self.title, 1.) }];
            for pull_request in &self.pull_requests {
                fields.push(Weighted::new(&format!("#{}", pull_request.number), 1.));
                fields.extend(pull_request.title.iter().filter(|title| !title.is_empty()).map(|title| Weighted::new(title, 0.5)));
            }
            fields.extend(self.branch.iter().map(|branch| bare_branch(branch)).filter(|branch| !branch.is_empty()).map(|branch| Weighted::new(branch, 0.6)));
            let places = [&self.project, &self.environment];
            fields.extend(places.into_iter().flatten().filter(|name| !name.is_empty()).map(|name| Weighted { context: true, ..Weighted::new(name, 0.25) }));
            fields
        })
    }

    /// When the user last wrote in it or opened it.
    pub fn used_at(&self) -> f64 {
        self.activity_at.unwrap_or(0.).max(self.opens.as_ref().map_or(0., |opens| opens.opened_at))
    }

    fn used(&self, now: f64) -> f64 {
        if self.untouched {
            return 0.65;
        }
        let recency = self.activity_at.map_or(0., |at| decay(now - at));
        let opens = self.opens.as_ref().map_or(0., |opens| opens.score * decay(now - opens.scored_at.unwrap_or(opens.opened_at)));
        let opens = if opens > 0. { 0.5 * (1. + opens).log2() } else { 0. };
        1. + recency + opens + (if self.pinned { 0.15 } else { 0. } - if self.settled { 0.15 } else { 0. })
    }

    /// The latest pick for this query, else the latest for one it starts.
    fn pick(&self, query: &str, now: f64) -> Option<&Pick> {
        let last = |matches: &dyn Fn(&Pick) -> bool| {
            let picks = self.opens.iter().flat_map(|opens| &opens.picks).filter(|pick| now - pick.at <= 21. * DAY && matches(pick));
            picks.reduce(|latest, pick| if pick.at > latest.at { pick } else { latest })
        };
        last(&|pick| pick.query == query).or_else(|| last(&|pick| query.encode_utf16().count() >= 3 && pick.query.starts_with(query)))
    }

    fn linked(&self, named: &Named) -> Option<Hint> {
        let hint = |label, name: String, title: &str| Hint { label, ranges: vec![0..name.chars().count()], text: if title.is_empty() { name } else { format!("{name} {title}") } };
        let pull_request = self.pull_requests.iter().find(|item| named.names(&item.number.to_string(), false, &item.references));
        let issue = || {
            self.issues.iter().find(|issue| {
                let key = issue.key.to_lowercase();
                let scoped = issue.key.starts_with('#').then(|| format!("{}{}", issue.scope, issue.key));
                named.names(key.strip_prefix('#').unwrap_or(&key), true, &[issue.url.clone()].into_iter().chain(scoped).collect::<Vec<_>>())
            })
        };
        pull_request.map(|item| hint("PR", format!("#{}", item.number), item.title.as_deref().unwrap_or_default())).or_else(|| issue().map(|issue| hint("Issue", issue.key.clone(), &issue.title)))
    }

    pub fn score(&self, query: &ThreadQuery, now: f64, typos: bool, picks: bool) -> Option<Match> {
        let found = match_fields(&query.fields, self.fields(), typos);
        let linked = query.named.as_ref().and_then(|named| self.linked(named));
        let by_reference = found.is_none() && linked.is_none() && (query.is_reference(&self.id) || self.pull_requests.iter().flat_map(|item| &item.references).any(|reference| query.is_reference(reference)));
        if found.is_none() && linked.is_none() && !by_reference {
            return None;
        }
        let context_only = found.as_ref().is_some_and(|found| found.context_only);
        let (quality, whole_words, strong) = match &found {
            _ if linked.is_some() => (WHOLE_NAME, true, true),
            Some(found) => (found.quality, found.whole_words, found.strong),
            None => (0.6, false, true),
        };
        let ranges = found.map(|found| found.ranges).unwrap_or_default();
        // Several words spread over unrelated names are a coincidence.
        if ranges.is_empty() && !by_reference && linked.is_none() && query.fields.text.contains(' ') {
            self.hint(&query.fields, typos)?;
        }
        let pick = if picks { self.pick(&query.picked, now) } else { None };
        let used = self.used(now);
        Some(Match {
            score: quality * used.min(2.5),
            used,
            quality,
            whole_words: Some(whole_words),
            // A thread's whole title never lifts it over a command of that name.
            group_quality: Some(quality.min(WHOLE_NAME - 0.01)),
            strong,
            ranges,
            picked_at: pick.map(|pick| pick.at),
            picked_exactly: pick.is_some_and(|pick| pick.query == query.picked),
            context_only: linked.is_none() && context_only && pick.is_none(),
            linked,
            settled: self.settled,
            by_reference,
        })
    }

    /// Why it matched, when its title does not say so.
    pub fn explain(&self, found: &Match, query: &ThreadQuery, typos: bool) -> Option<Hint> {
        if !found.ranges.is_empty() {
            return None;
        }
        let reference = || found.by_reference.then(|| Hint { label: "ID or link", text: query.query.text.clone(), ranges: vec![] });
        found.linked.clone().or_else(reference).or_else(|| self.hint(&query.fields, typos))
    }

    fn hint(&self, query: &Query, typos: bool) -> Option<Hint> {
        let holds = |text: &str, query: &Query| match_fields(query, &[Weighted::new(text, 1.)], typos).map(|found| found.ranges);
        let candidates: Vec<(&'static str, String)> = self
            .pull_requests
            .iter()
            .map(|item| ("PR", format!("#{}{}", item.number, item.title.as_ref().filter(|title| !title.is_empty()).map(|title| format!(" {title}")).unwrap_or_default())))
            .chain(self.branch.as_ref().map(|branch| ("Branch", bare_branch(branch).to_owned())))
            .chain(self.project.as_ref().map(|name| ("Project", name.clone())))
            .chain(self.environment.as_ref().map(|name| ("Environment", name.clone())))
            .filter(|(_, text)| !text.is_empty())
            .collect();
        let hint_for = |query: &Query| candidates.iter().find_map(|(label, text)| Some(Hint { label, text: text.clone(), ranges: holds(text, query)? }));
        if let Some(hint) = hint_for(query) {
            return Some(hint);
        }
        let (mut in_project, mut rest, mut words) = (Vec::new(), Vec::new(), 0);
        for token in query.tokens.iter().filter(|token| !(query.filler_optional && token.is_filler)) {
            words += 1;
            let word: String = token.text.iter().collect();
            let alone = Query::folded(&word, false);
            let held = |name: &Option<String>| name.as_ref().filter(|name| !name.is_empty()).and_then(|name| holds(name, &alone));
            match held(&self.project) {
                Some(ranges) => in_project.extend(ranges),
                None if held(&self.environment).is_none() => rest.push(word),
                None => {}
            }
        }
        if rest.len() == words {
            return None;
        }
        if !rest.is_empty() {
            return hint_for(&Query::folded(&rest.join(" "), false));
        }
        let project = self.project.clone().filter(|name| !name.is_empty() && !in_project.is_empty())?;
        Some(Hint { label: "Project", text: project, ranges: merge(in_project) })
    }
}

/// Whether a message holds the query's words as typed.
pub fn is_phrase(quality: f64) -> bool {
    quality >= 1.25
}

pub fn is_message_word(quality: f64) -> bool {
    quality >= 0.8
}

pub fn is_whole_name(quality: f64) -> bool {
    quality >= WHOLE_NAME
}

fn class(quality: f64) -> u8 {
    match quality {
        _ if is_whole_name(quality) => 3,
        0.7.. => 2,
        0.4.. => 1,
        _ => 0,
    }
}

/// Better first.
fn compare(left: &Match, right: &Match) -> Ordering {
    let more = |left: f64, right: f64| right.partial_cmp(&left).unwrap_or(Ordering::Equal);
    let exactly = |found: &Match| if found.picked_exactly { found.picked_at.unwrap_or(0.) } else { 0. };
    let whole = |found: &Match| found.whole_words.unwrap_or(found.quality >= WHOLE_WORD);
    let (left_class, right_class) = (class(left.quality), class(right.quality));
    right.linked.is_some().cmp(&left.linked.is_some())
        .then_with(|| right_class.min(2).cmp(&left_class.min(2)))
        .then_with(|| more(exactly(left), exactly(right)))
        .then_with(|| right_class.cmp(&left_class))
        .then_with(|| more(left.picked_at.unwrap_or(0.), right.picked_at.unwrap_or(0.)))
        .then_with(|| whole(right).cmp(&whole(left)))
        .then_with(|| more(left.score, right.score))
        .then_with(|| left.settled.cmp(&right.settled))
        .then_with(|| more(left.used, right.used))
}

/// Ranks the items of each group and the groups by their best item. Typos count only when nothing
/// matches at the start of a word: beside real matches they are noise. Returns the groups' places
/// with their items' places, and whether typos counted.
pub fn rank(sizes: &[(usize, Option<usize>)], score: impl Fn(usize, usize, bool) -> Option<Match>) -> (Vec<(usize, Vec<(usize, Match)>)>, bool) {
    let pass = |typos: bool| {
        let mut has_strong = false;
        let mut groups = Vec::new();
        for (group, (size, limit)) in sizes.iter().enumerate() {
            let mut found: Vec<(usize, Match)> = (0..*size).filter_map(|item| Some((item, score(group, item, typos)?))).collect();
            has_strong |= found.iter().any(|(_, found)| found.strong);
            let Some(best) = found.iter().map(|(_, found)| class(found.group_quality.unwrap_or(found.quality))).max() else { continue };
            found.sort_by(|(_, left), (_, right)| compare(left, right));
            found.truncate(limit.unwrap_or(usize::MAX));
            groups.push((best, (group, found)));
        }
        groups.sort_by_key(|(best, _)| std::cmp::Reverse(*best));
        (has_strong, groups.into_iter().map(|(_, group)| group).collect::<Vec<_>>())
    };
    match pass(false) {
        (true, groups) => (groups, false),
        (false, _) => (pass(true).1, true),
    }
}

/// The threads that match what is typed, best first, by their place in the list. `picks` lifts those
/// chosen for the same words before; a list that filters in place leaves that off, as nothing there
/// says why they come first. `Subject::explain` tells why a thread matched whose title does not show it.
pub fn rank_threads(threads: &[&Subject], typed: &str, now: f64, limit: Option<usize>, picks: bool) -> Vec<(usize, Match)> {
    let query = ThreadQuery::new(typed);
    let (groups, _) = rank(&[(threads.len(), limit)], |_, at, typos| threads[at].score(&query, now, typos, picks));
    groups.into_iter().next().map(|(_, found)| found).unwrap_or_default()
}

/// A thread with a message that matches.
#[derive(Clone, Debug, Default)]
pub struct Message {
    pub thread: String,
    pub by_user: bool,
    pub quality: f64,
    pub hits: f64,
    pub written_at: String,
    pub snippet: String,
}

/// Best first, without threads that match better by their title.
pub fn rank_messages(messages: Vec<Message>, subjects: &HashMap<String, &Subject>, typed: &str, now: f64) -> Vec<Message> {
    let query = ThreadQuery::new(typed);
    let mut ranked: Vec<(u8, f64, f64, Message)> = messages
        .into_iter()
        .filter_map(|message| {
            let subject = subjects.get(&message.thread)?;
            let tier = if is_phrase(message.quality) { 2 } else { u8::from(is_message_word(message.quality)) };
            if subject.score(&query, now, false, false).is_some_and(|title| tier < 2 || is_whole_name(title.quality)) {
                return None;
            }
            let picked = subject.pick(&query.picked, now).map_or(0., |pick| pick.at);
            let score = (1. + (1. + message.hits).log2()) * subject.used(now).min(2.5) * if message.by_user { 1.35 } else { 1. };
            Some((tier, picked, score, message))
        })
        .collect();
    let more = |left: f64, right: f64| right.partial_cmp(&left).unwrap_or(Ordering::Equal);
    ranked.sort_by(|(tier, picked, score, message), (other_tier, other_picked, other_score, other)| {
        other_tier.cmp(tier).then_with(|| more(*picked, *other_picked)).then_with(|| more(message.quality, other.quality)).then_with(|| more(*score, *other_score)).then_with(|| other.written_at.cmp(&message.written_at))
    });
    ranked.into_iter().map(|(.., message)| message).collect()
}

/// The words typed that messages are searched for: those of three letters, or of two Chinese,
/// Japanese or Korean characters.
fn searched_words(typed: &str) -> Vec<String> {
    let is_east_asian = |c: char| is_cjk(c) || matches!(c, '\u{ac00}'..='\u{d7af}');
    let is_long = |word: &&str| word.to_lowercase().chars().count() >= 3 || word.chars().count() == 2 && word.chars().any(is_east_asian);
    ComposingNormalizerBorrowed::new_nfc().normalize(unwrap(typed)).split_whitespace().filter(is_long).map(str::to_owned).collect()
}

/// Whether the server can look for this in messages.
pub fn searches_messages(typed: &str) -> bool {
    !searched_words(typed).is_empty()
}

/// The bytes of a message's excerpt that hold what was typed.
pub fn highlights(text: &str, typed: &str) -> Vec<Range<usize>> {
    let field = Field::new(text);
    let query = Query::new(typed);
    let searched = searched_words(typed);
    if query.is_empty() {
        return vec![];
    }
    let ranges = if query.exact {
        if query.tokens.len() == 1 && searched.is_empty() {
            return vec![];
        }
        let mut lit: Ranges = Vec::new();
        for found in find_phrases(&field, &query) {
            if lit.last().is_none_or(|last| found.start >= last.end) {
                lit.push(found);
            }
        }
        lit
    } else {
        let words: Vec<(bool, Query)> = searched.iter().map(|word| (word.chars().count() < 4, Query::new(word))).collect();
        let hits = |needs_start: bool, token: &Token| -> Vec<Range<usize>> {
            let starts = |at: &usize| !needs_start || token.own_boundary || field.starts[*at];
            places(&field.text, token.text[0]).filter(starts).filter_map(|at| Some(at..word_end_at(&field.text, &token.text, at)?)).collect()
        };
        merge(words.iter().flat_map(|(needs_start, word)| word.tokens.iter().flat_map(|token| hits(*needs_start, token))).collect())
    };
    byte_ranges(text, &ranges)
}

pub fn byte_ranges(text: &str, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    let bytes: Vec<usize> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
    ranges.iter().filter(|range| range.end < bytes.len()).map(|range| bytes[range.start]..bytes[range.end]).collect()
}

/// A project's folder without the user's home, so an account name does not match every project.
pub fn path_words(folder: &str) -> String {
    let folder = folder.replace('\\', "/");
    let folder = match folder.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => &folder[2..],
        _ => &folder,
    };
    let parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    let lower: Vec<String> = parts.iter().map(|part| part.to_lowercase()).collect();
    let skipped = match lower.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["users" | "home", ..] => 2,
        ["root", ..] => 1,
        ["var", "home", ..] => 3,
        ["mnt", drive, "users", ..] if drive.len() == 1 => 4,
        _ => 0,
    };
    parts[skipped.min(parts.len())..].join("/")
}

#[cfg(test)]
mod tests;
