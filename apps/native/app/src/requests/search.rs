//! Model search. Ports `modelSearch.ts` and the scoring it uses from `packages/shared`.
use rs3_wire::generated::ServerProviderModel as Model;
use std::sync::LazyLock;
use regex::Regex;

const EXACT: i64 = -1000;
const FAVORITE: i64 = 24;

/// Lower case, accents dropped from Latin letters.
pub fn fold(text: &str) -> String {
    let text = text.trim().to_lowercase();
    if text.is_ascii() {
        return text;
    }
    text.chars().fold(String::with_capacity(text.len()), |mut folded, c| {
        match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => folded.push('a'),
            'æ' => folded.push_str("ae"),
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => folded.push('c'),
            'ð' | 'ď' | 'đ' => folded.push('d'),
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => folded.push('e'),
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => folded.push('g'),
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => folded.push('i'),
            'ł' | 'ĺ' | 'ļ' | 'ľ' => folded.push('l'),
            'ñ' | 'ń' | 'ņ' | 'ň' => folded.push('n'),
            'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => folded.push('o'),
            'œ' => folded.push_str("oe"),
            'ŕ' | 'ř' => folded.push('r'),
            'ß' => folded.push_str("ss"),
            'ś' | 'ŝ' | 'ş' | 'š' => folded.push('s'),
            'ţ' | 'ť' => folded.push('t'),
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => folded.push('u'),
            'ý' | 'ÿ' => folded.push('y'),
            'ź' | 'ż' | 'ž' => folded.push('z'),
            'ς' => folded.push('σ'),
            '\u{300}'..='\u{36f}' => {}
            c => folded.push(c),
        }
        folded
    })
}

/// The words of a query, folded.
pub fn words(query: &str) -> Vec<String> {
    fold(query).split_whitespace().map(str::to_owned).collect()
}

/// How well a model matches, lower first. None when a word matches nothing.
pub fn score(model: &Model, provider: &str, favorite: bool, words: &[String]) -> Option<i64> {
    static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
    let field = |text: Option<&str>| fold(text.unwrap_or_default());
    let (name, short, slug) = (field(Some(&model.name)), field(model.short_name.as_deref()), field(Some(&model.slug)));
    let query = words.join(" ");
    if [&name, &short, &slug].iter().any(|field| SPACES.replace_all(field, " ") == query) {
        return Some(EXACT);
    }
    let (backend, provider) = (field(model.sub_provider.as_deref()), fold(provider));
    let all = [&name, &short, &backend, &provider].into_iter().filter(|field| !field.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" ");
    // A field keeps its place's weight when an earlier one is missing.
    let fields = [name, short, backend, String::new(), provider, all, slug];
    let mut total = 0;
    for word in words {
        let direct = fields.iter().enumerate().find_map(|(place, field)| Some(place as i64 * 10 + direct(field, word)?));
        let near = || {
            let near = |(place, field): (usize, &String)| Some(place as i64 * 10 + 100 + subsequence(field, word)?);
            if word.chars().count() < 3 { None } else { fields.iter().enumerate().filter_map(near).min() }
        };
        total += direct.or_else(near)?;
    }
    Some(if favorite { total - FAVORITE } else { total })
}

fn direct(field: &str, word: &str) -> Option<i64> {
    if field.is_empty() {
        None
    } else if field == word {
        Some(0)
    } else if field.starts_with(word) {
        Some(2)
    } else if field.match_indices(word).any(|(at, _)| field[..at].ends_with([' ', '-', '_', '/'])) {
        Some(4)
    } else {
        field.contains(word).then_some(6)
    }
}

/// The word's letters in order, with a cost for each letter between them.
fn subsequence(field: &str, word: &str) -> Option<i64> {
    let mut letters = field.chars().enumerate();
    let (mut first, mut last, mut gaps) = (None, 0, 0);
    for letter in word.chars() {
        let (at, _) = letters.find(|(_, c)| *c == letter)?;
        if first.is_some() {
            gaps += at as i64 - last - 1;
        }
        first.get_or_insert(at as i64);
        last = at as i64;
    }
    Some(gaps * 3 + last - first? + 1 - word.chars().count() as i64)
}
