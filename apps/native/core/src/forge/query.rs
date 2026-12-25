//! What a typed merge request search means, as `pullRequestQuery.ts` reads it.
use rs3_wire::generated::{Checks, Draft, PullRequestListFilters as Filters, Review};
use std::ops::Range;

const IGNORED: &str = "archived assignee base closed commenter comments created head in interactions involves language linked mentions merged milestone no org project reactions repo review-involves review-requested reviewed-by sort state team team-review-requested team-review-requested-user updated user user-review-requested";
const MAX_VALUES: usize = 10;
const MAX_LENGTH: usize = 200;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Typed {
    pub text: String,
    pub filters: Filters,
    /// Two authors were asked for, which nothing matches and no filter can say.
    pub authors_conflict: bool,
}

fn space(c: char) -> bool {
    c.is_whitespace() && c != '\u{85}' || c == '\u{feff}'
}

/// At most `limit` UTF-16 units, as the server counts them.
pub fn bounded(text: &str, limit: usize) -> String {
    let mut units = 0;
    let end = text.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > limit
    });
    text[..end.map_or(text.len(), |(at, _)| at)].trim_matches(space).to_owned()
}

/// Where the quoted phrase that opens at `at` ends. `\"` is a quote inside it, unless the phrase
/// has to end there.
fn quoted(text: &str, at: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let (mut next, mut fallback) = (at + 1, None);
    while next < bytes.len() {
        match bytes[next] {
            b'"' => return Some(next + 1),
            b'\\' if bytes.get(next + 1) == Some(&b'"') => {
                if text[next + 2..].chars().next().is_none_or(|c| space(c) || c == ',') {
                    return Some(next + 2);
                }
                fallback = Some(next + 2);
                next += 2;
            }
            _ => next += 1,
        }
    }
    fallback
}

/// Runs of characters that are not `ends`, with quoted phrases kept whole.
fn runs(text: &str, ends: impl Fn(char) -> bool) -> Vec<Range<usize>> {
    let (mut found, mut start, mut at) = (vec![], None, 0);
    while let Some(c) = text[at..].chars().next() {
        let next = match c {
            '"' => quoted(text, at),
            c if ends(c) => None,
            c => Some(at + c.len_utf8()),
        };
        match next {
            Some(next) => {
                start.get_or_insert(at);
                at = next;
            }
            None => {
                found.extend(start.take().map(|start| start..at));
                at += c.len_utf8();
            }
        }
    }
    found.extend(start.map(|start| start..at));
    found
}

fn tokens(raw: &str) -> Vec<Range<usize>> {
    runs(raw, space)
}

fn value(raw: &str) -> String {
    let (mut out, mut at) = (String::new(), 0);
    while let Some(c) = raw[at..].chars().next() {
        if c != '"' {
            out.push(c);
            at += c.len_utf8();
        } else if let Some(end) = quoted(raw, at) {
            out.push_str(&raw[at + 1..end - 1].replace("\\\"", "\""));
            at = end;
        } else {
            at += 1;
        }
    }
    out.trim_matches(space).to_owned()
}

fn list(raw: &str) -> Vec<String> {
    runs(raw, |c| c == ',').into_iter().map(|part| value(&raw[part])).filter(|part| !part.is_empty()).collect()
}

fn label_key(name: &str) -> String {
    name.trim_matches(space).to_lowercase()
}

fn group_key(group: &[String]) -> Vec<String> {
    let mut keys: Vec<String> = group.iter().map(|name| label_key(name)).collect();
    keys.sort();
    keys.dedup();
    keys
}

fn unique<T, K: PartialEq>(values: impl IntoIterator<Item = T>, key: impl Fn(&T) -> K) -> Vec<T> {
    let mut kept: Vec<(K, T)> = vec![];
    for value in values {
        let key = key(&value);
        if !kept.iter().any(|(held, _)| *held == key) {
            kept.push((key, value));
        }
    }
    kept.into_iter().map(|(_, value)| value).collect()
}

fn names(found: Vec<String>) -> Vec<String> {
    let mut names = unique(found.iter().map(|name| bounded(name, MAX_LENGTH)).filter(|name| !name.is_empty()), |name| label_key(name));
    names.truncate(MAX_VALUES);
    names
}

pub fn author_key(login: &str) -> String {
    let login = login.to_lowercase();
    if login == "@me" { "me".into() } else { login }
}

/// `-label:bug` as whether it is negated, its name and its raw value.
fn qualifier(token: &str) -> Option<(bool, &str, &str)> {
    let (negated, rest) = token.strip_prefix('-').map_or((false, token), |rest| (true, rest));
    let (name, raw) = rest.split_once(':')?;
    let named = name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (named && !raw.contains(['\n', '\r', '\u{2028}', '\u{2029}'])).then_some((negated, name, raw))
}

pub fn parse(raw: &str) -> Typed {
    let (mut text, mut labels, mut excluded) = (vec![], vec![], vec![]);
    let mut author: Option<Option<String>> = None;
    let mut filters = Filters::default();
    for token in tokens(raw).into_iter().map(|token| &raw[token]) {
        let found = qualifier(token).map(|(negated, name, raw)| (negated, name, raw, value(raw))).filter(|found| !found.3.is_empty());
        if let Some((negated, name, raw, value)) = found {
            let (key, lower) = (name.to_ascii_lowercase(), value.to_lowercase());
            match key.as_str() {
                "label" => {
                    let names = names(list(raw));
                    if !names.is_empty() {
                        if negated { excluded.extend(names) } else { labels.push(names) }
                        continue;
                    }
                }
                "author" => {
                    if !negated {
                        let bare = value.strip_prefix('@').filter(|rest| !rest.eq_ignore_ascii_case("me") && rest.starts_with(|c| !space(c) && c != '@'));
                        let login = bounded(bare.unwrap_or(&value), MAX_LENGTH);
                        author = match author {
                            None => Some(Some(login)),
                            Some(Some(held)) if author_key(&held) == author_key(&login) => Some(Some(held)),
                            _ => Some(None),
                        };
                    }
                    continue;
                }
                "draft" if lower == "true" || lower == "false" => {
                    filters.draft = Some(if (lower == "true") != negated { Draft::Only } else { Draft::Hide });
                    continue;
                }
                "review" => {
                    let review = match lower.as_str() {
                        "approved" => Some(Review::Approved),
                        "changes_requested" | "changes-requested" => Some(Review::ChangesRequested),
                        "required" | "review-required" => Some(Review::ReviewRequired),
                        "none" => Some(Review::None),
                        _ => None,
                    };
                    if review.is_some() {
                        if !negated {
                            filters.review = review;
                        }
                        continue;
                    }
                }
                "status" if lower == "pending" => continue,
                "status" | "checks" => {
                    let checks = match lower.as_str() {
                        "success" | "passing" => Some(Checks::Passing),
                        "failure" | "failing" => Some(Checks::Failing),
                        _ => None,
                    };
                    if checks.is_some() {
                        if !negated {
                            filters.checks = checks;
                        }
                        continue;
                    }
                }
                "is" => {
                    if lower == "draft" {
                        filters.draft = Some(if negated { Draft::Hide } else { Draft::Only });
                    }
                    continue;
                }
                "draft" => {}
                key if IGNORED.split(' ').any(|ignored| ignored == key) => continue,
                "type" if !negated && lower == "pr" => continue,
                _ if !value.starts_with('/') && !drive(token) => {
                    // A scoped label, such as `area:web`.
                    let namespace = format!("{name}:");
                    let parts = list(&format!("{namespace}{raw}")).into_iter().enumerate();
                    let scoped = parts.map(|(index, part)| if index == 0 || part.contains(':') { part } else { format!("{namespace}{part}") });
                    let names = names(scoped.enumerate().filter(|(index, part)| *index > 0 || *part != namespace).map(|(_, part)| part).collect());
                    if !names.is_empty() {
                        if negated { excluded.extend(names) } else { labels.push(names) }
                        continue;
                    }
                }
                _ => {}
            }
        }
        let phrase = token.starts_with('"') && quoted(token, 0) == Some(token.len());
        let words = if phrase { value(token) } else { token.to_owned() };
        if !words.is_empty() {
            text.push(words);
        }
    }
    let mut labels = unique(labels, |group| group_key(group));
    let mut excluded = unique(excluded, |name| label_key(name));
    labels.truncate(MAX_VALUES);
    excluded.truncate(MAX_VALUES);
    filters.labels = (!labels.is_empty()).then_some(labels);
    filters.excluded_labels = (!excluded.is_empty()).then_some(excluded);
    let authors_conflict = author == Some(None);
    filters.author = author.flatten();
    Typed { text: bounded(&text.join(" "), MAX_LENGTH), filters, authors_conflict }
}

/// Whether a token is a Windows path, whose drive would read as a label's scope.
fn drive(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

/// The menu's filters with the typed ones over them.
pub fn combine(menu: &Filters, typed: &Typed) -> Filters {
    let labels = unique([&menu.labels, &typed.filters.labels].into_iter().flatten().flatten().cloned(), |group| group_key(group));
    let excluded = unique([&menu.excluded_labels, &typed.filters.excluded_labels].into_iter().flatten().flatten().cloned(), |name| label_key(name));
    Filters {
        author: if typed.authors_conflict { None } else { typed.filters.author.clone().or_else(|| menu.author.clone()) },
        checks: typed.filters.checks.clone().or_else(|| menu.checks.clone()),
        draft: typed.filters.draft.clone().or_else(|| menu.draft.clone()),
        review: typed.filters.review.clone().or_else(|| menu.review.clone()),
        labels: (!labels.is_empty()).then_some(labels),
        excluded_labels: (!excluded.is_empty()).then_some(excluded),
    }
}

pub fn bound(mut filters: Filters) -> Filters {
    filters.labels.iter_mut().for_each(|labels| labels.truncate(MAX_VALUES));
    filters.excluded_labels.iter_mut().for_each(|labels| labels.truncate(MAX_VALUES));
    filters
}

fn menu_author(author: Option<&String>) -> Option<String> {
    author.map(|author| if author_key(author) == "me" { "me".into() } else { author.clone() })
}

/// What the filter menu shows as chosen: what was typed, else what was picked.
pub fn shown(typed: &Typed, menu: &Filters) -> Filters {
    let author = if typed.authors_conflict { None } else { typed.filters.author.as_ref().or(menu.author.as_ref()) };
    Filters {
        author: menu_author(author),
        draft: typed.filters.draft.clone().or_else(|| menu.draft.clone()),
        review: typed.filters.review.clone().or_else(|| menu.review.clone()),
        checks: typed.filters.checks.clone().or_else(|| menu.checks.clone()),
        ..menu.clone()
    }
}

/// Picks `next` in the menu. A typed qualifier it contradicts leaves the search text.
pub fn change(query: &str, menu: &Filters, next: &Filters, reset: bool) -> (String, Filters) {
    let shown = shown(&parse(query), menu);
    let author = reset || menu_author(next.author.as_ref()) != shown.author;
    let (draft, review, checks) = (reset || next.draft != shown.draft, reset || next.review != shown.review, reset || next.checks != shown.checks);
    let mut kept = query.to_owned();
    for token in tokens(query).into_iter().rev() {
        let typed = parse(&query[token.clone()]).filters;
        if author && typed.author.is_some() || draft && typed.draft.is_some() || review && typed.review.is_some() || checks && typed.checks.is_some() {
            kept = format!("{}{}", &kept[..token.start], kept[token.end..].trim_start_matches(space));
        }
    }
    let query = if kept == query { kept } else { kept.trim_matches(space).to_owned() };
    let pick = |changed: bool| if changed { next } else { menu };
    let filters = Filters { author: pick(author).author.clone(), draft: pick(draft).draft.clone(), review: pick(review).review.clone(), checks: pick(checks).checks.clone(), ..next.clone() };
    (query, filters)
}

/// Byte range at the caret, excluding any opening parentheses.
pub fn mention(text: &str, cursor: usize) -> Option<std::ops::Range<usize>> {
    use std::sync::LazyLock;
    static TOKEN: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^@[\p{L}\p{N}_][\p{L}\p{M}\p{N}_.-]*$|^@$").unwrap());
    let boundary = |c: char| c.is_whitespace() || matches!(c, '。' | '，' | '、' | '！' | '？' | '،' | '؛' | '؟' | '۔');
    if text.get(cursor..)?.starts_with(|c| c != ')' && !boundary(c)) {
        return None;
    }
    let token = text.get(..cursor)?.rsplit(boundary).next()?.trim_start_matches('(');
    TOKEN.is_match(token).then_some(cursor - token.len()..cursor)
}
