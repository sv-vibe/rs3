//! Ranks settings for a search. Ports `searchSettings` in `settingsSearch.ts`.

/// One setting as search knows it.
#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    pub title: &'a str,
    /// The name of its page.
    pub page: &'a str,
    pub terms: &'a str,
    /// Listed after all others.
    pub is_secondary: bool,
}

/// Lower case, without accents, and with single spaces.
fn fold(text: &str) -> String {
    let lower = text.to_lowercase();
    let plain = lower.chars().map(|c| match c {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' | 'ø' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        c => c,
    });
    plain.collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Indexes into `entries`, best first.
pub fn search(query: &str, entries: &[Entry]) -> Vec<usize> {
    let query = fold(query);
    if query.is_empty() {
        return vec![];
    }
    let words: Vec<&str> = query.split(' ').collect();
    let mut found: Vec<(bool, u8, usize)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let title = fold(entry.title);
        let fields = [title.clone(), fold(entry.page), fold(entry.terms)];
        if !words.iter().all(|word| fields.iter().any(|field| field.contains(word))) {
            continue;
        }
        let rank = match () {
            _ if title == query => 5,
            _ if title.starts_with(&query) => 4,
            _ if title.contains(&query) => 3,
            _ if words.iter().all(|word| title.contains(word)) => 2,
            _ => u8::from(fields.iter().any(|field| field.contains(&query))),
        };
        found.push((entry.is_secondary, 5 - rank, index));
    }
    found.sort_unstable();
    found.into_iter().map(|(.., index)| index).collect()
}
