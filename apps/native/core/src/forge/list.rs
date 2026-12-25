//! Merges, groups and orders merge request lists, as `pullRequestListMerge.ts` and
//! `pullRequestList.logic.ts` do.
use super::query::author_key;
use rs3_wire::generated::{
    Draft, PullRequestChecksState as Checks, PullRequestInvolvement as Involvement, PullRequestListEntry as Entry, PullRequestListFilters as Filters, PullRequestListProjectError, PullRequestListResult,
    PullRequestMergeability, PullRequestProviderSummary, PullRequestReviewDecision as Decision, PullRequestState as State, Review,
};
use serde::{Deserialize, Serialize};
use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, HashMap};

/// A row, with the environment that answered it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub environment: String,
    pub entry: Entry,
}

impl Row {
    pub fn key(&self) -> String {
        format!("{}:{}:{}#{}", self.environment, self.entry.host, self.entry.repository, self.entry.number)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Merged {
    /// Signed-in accounts, by environment and host.
    pub viewers: HashMap<(String, String), String>,
    pub providers: Vec<PullRequestProviderSummary>,
    pub rows: Vec<Row>,
    pub errors: Vec<(String, PullRequestListProjectError)>,
    pub truncated: bool,
    /// Where each environment's next page starts.
    pub cursors: BTreeMap<String, BTreeMap<String, String>>,
}

pub fn time(iso: &str) -> Option<i64> {
    iso.parse::<jiff::Timestamp>().ok().map(|time| time.as_millisecond())
}

/// Newest first; a row without a time comes last.
fn recency(row: &Row) -> (bool, Reverse<i64>) {
    let time = time(&row.entry.updated_at);
    (time.is_none(), Reverse(time.unwrap_or_default()))
}

pub fn sort_by_recency(rows: &mut [Row]) {
    rows.sort_by_cached_key(recency);
}

pub fn merge<'a>(answers: impl IntoIterator<Item = (&'a str, &'a PullRequestListResult)>) -> Merged {
    let mut merged = Merged::default();
    let mut places: HashMap<String, usize> = HashMap::new();
    for (environment, answer) in answers {
        for (host, login) in &answer.viewers {
            merged.viewers.insert((environment.to_owned(), host.clone()), login.clone());
        }
        for provider in &answer.providers {
            match merged.providers.iter_mut().find(|held| held.host == provider.host) {
                None => merged.providers.push(provider.clone()),
                Some(held) => {
                    let (count, searches, configured) = (held.project_count + provider.project_count, held.searches_on_host && provider.searches_on_host, held.configured || provider.configured);
                    if !held.configured {
                        *held = provider.clone();
                    }
                    (held.project_count, held.searches_on_host, held.configured) = (count, searches, configured);
                }
            }
        }
        for entry in &answer.entries {
            let row = Row { environment: environment.to_owned(), entry: entry.clone() };
            match places.get(&entry.url) {
                None => {
                    places.insert(entry.url.clone(), merged.rows.len());
                    merged.rows.push(row);
                }
                Some(&place) => {
                    let held = &mut merged.rows[place];
                    if held.environment == environment && entry.updated_at > held.entry.updated_at {
                        *held = row;
                    }
                }
            }
        }
        merged.errors.extend(answer.errors.iter().map(|error| (environment.to_owned(), error.clone())));
        merged.truncated |= answer.truncated;
        if !answer.next_cursors.is_empty() {
            merged.cursors.entry(environment.to_owned()).or_default().extend(answer.next_cursors.clone());
        }
    }
    sort_by_recency(&mut merged.rows);
    merged
}

/// Match the web search without stripping marks from non-Latin scripts.
pub fn fold(text: &str) -> String {
    use std::sync::LazyLock;
    use unicode_normalization::UnicodeNormalization;
    static LATIN: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\p{Latin}\p{M}*").unwrap());
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let lower: String = text.to_lowercase().replace('ς', "σ").nfc().collect();
    LATIN.replace_all(&lower, |letters: &regex::Captures| {
        let mut folded = String::new();
        for c in letters[0].chars() {
            folded.push_str(match c {
                'ŀ' | 'ł' => "l",
                'ŉ' | 'ŋ' => "n",
                'đ' | 'ð' => "d",
                'ß' => "ss",
                'ø' => "o",
                'æ' => "ae",
                'œ' => "oe",
                'þ' => "th",
                'ħ' => "h",
                'ı' => "i",
                'ĸ' => "q",
                'ŧ' => "t",
                _ => { folded.push(c); continue; }
            });
        }
        folded.nfkd().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).collect::<String>()
    }).into_owned()
}

pub fn matches_query(entry: &Entry, query: &str) -> bool {
    let author = entry.author.as_ref().map_or("", |author| &author.login);
    let hay = fold(&format!("#{} {} {} {} {author}", entry.number, entry.title, entry.repository, entry.head_branch));
    fold(query).split_whitespace().all(|term| hay.contains(term))
}

fn score(entry: &Entry, query: &str) -> i32 {
    let needle = fold(query.trim());
    let title = fold(&entry.title);
    let terms: Vec<&str> = needle.split_whitespace().collect();
    match () {
        _ if needle.is_empty() => 0,
        _ if entry.number.to_string() == needle.strip_prefix('#').unwrap_or(&needle) => 100,
        _ if title == needle => 90,
        _ if title.contains(&needle) => 80,
        _ if terms.len() > 1 && terms.iter().all(|term| title.contains(term)) => 70,
        _ if fold(&entry.head_branch).contains(&needle) => 60,
        _ if entry.author.as_ref().is_some_and(|author| fold(&author.login).contains(&needle)) => 50,
        _ if fold(&entry.repository).contains(&needle) => 40,
        _ if terms.iter().any(|term| title.contains(term)) => 30,
        _ => 10,
    }
}

pub fn rank_matches(rows: &mut [Row], query: &str) {
    rows.sort_by_cached_key(|row| (Reverse(score(&row.entry, query)), recency(row)));
}

pub fn viewer(row: &Row, viewers: &HashMap<(String, String), String>) -> Option<String> {
    let known = row.entry.viewer.as_ref().or_else(|| viewers.get(&(row.environment.clone(), row.entry.host.clone())));
    known.map(|login| login.trim().to_lowercase()).filter(|login| !login.is_empty())
}

pub fn matches_filters(entry: &Entry, filters: &Filters, viewer: Option<&str>) -> bool {
    let has = |label: &String| entry.labels.iter().any(|held| held.name.trim().to_lowercase() == label.trim().to_lowercase());
    let author = |wanted: &String| {
        let wanted = wanted.trim();
        let wanted = viewer.filter(|viewer| author_key(wanted) == "me" && !viewer.trim().is_empty()).unwrap_or(wanted);
        entry.author.as_ref().is_some_and(|author| author.login.to_lowercase() == wanted.to_lowercase())
    };
    filters.draft.as_ref().is_none_or(|draft| entry.is_draft == (*draft == Draft::Only))
        && filters.review.as_ref().is_none_or(|review| match review {
            Review::None => entry.review_decision.is_none(),
            review => entry.review_decision.as_ref().is_some_and(|decision| decision.as_str() == review.as_str()),
        })
        && filters.checks.as_ref().is_none_or(|checks| entry.checks_state.as_ref().is_none_or(|state| state.as_str() == checks.as_str()))
        && filters.labels.iter().flatten().all(|group| group.iter().any(has))
        && !filters.excluded_labels.iter().flatten().any(has)
        && filters.author.as_ref().is_none_or(author)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Authored,
    ReviewRequested,
    Others,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::Authored => "Authored",
            Group::ReviewRequested => "Review requested",
            Group::Others => "Others",
        }
    }
}

pub fn authored(row: &Row, viewers: &HashMap<(String, String), String>) -> bool {
    viewer(row, viewers).is_some_and(|viewer| row.entry.author.as_ref().is_some_and(|author| author.login.trim().to_lowercase() == viewer))
}

pub fn group(rows: Vec<Row>, viewers: &HashMap<(String, String), String>) -> Vec<(Group, Vec<Row>)> {
    let mut groups = [(Group::Authored, vec![]), (Group::ReviewRequested, vec![]), (Group::Others, vec![])];
    for row in rows {
        let place = if authored(&row, viewers) { 0 } else if row.entry.viewer_review_requested { 1 } else { 2 };
        groups[place].1.push(row);
    }
    groups.into_iter().filter(|(_, rows)| !rows.is_empty()).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sort {
    #[default]
    Ready,
    Blocked,
    Updated,
    Newest,
    Oldest,
    Largest,
    Smallest,
}

fn readiness(entry: &Entry) -> u8 {
    let passing = entry.checks_state == Some(Checks::Passing);
    match () {
        _ if entry.mergeability == PullRequestMergeability::Conflicting => 4,
        _ if entry.state != State::Open => 3,
        _ if entry.is_draft => 2,
        _ if passing && entry.review_decision == Some(Decision::Approved) => 0,
        _ if passing => 1,
        _ => 2,
    }
}

fn author_priority(entry: &Entry) -> u8 {
    match () {
        _ if entry.state != State::Open => 6,
        _ if entry.mergeability == PullRequestMergeability::Conflicting => 0,
        _ if entry.review_decision == Some(Decision::ChangesRequested) => 1,
        _ if entry.checks_state == Some(Checks::Failing) => 2,
        _ if entry.is_draft => 3,
        _ if entry.checks_state == Some(Checks::Passing) && entry.review_decision == Some(Decision::Approved) => 5,
        _ => 4,
    }
}

/// Orders each group. `searching` keeps the order of a search, which is by match.
pub fn sort_groups(groups: &mut [(Group, Vec<Row>)], sort: Sort, searching: bool, measured: impl Fn(&Row) -> bool, involvement: &Involvement) {
    let size = |row: &Row| row.entry.additions + row.entry.deletions;
    for (group, rows) in groups {
        match sort {
            Sort::Ready | Sort::Blocked if searching => {}
            Sort::Ready => rows.sort_by_cached_key(|row| (readiness(&row.entry), !measured(row), size(row), recency(row))),
            Sort::Blocked => match (*group, involvement) {
                (Group::Authored, _) | (Group::Others, Involvement::Authored) => rows.sort_by_cached_key(|row| (author_priority(&row.entry), recency(row))),
                (Group::ReviewRequested, _) | (Group::Others, Involvement::Reviewing) => rows.sort_by_cached_key(|row| (row.entry.state != State::Open, recency(row))),
                _ => {}
            },
            Sort::Updated => {}
            Sort::Newest | Sort::Oldest | Sort::Largest | Sort::Smallest => {
                let by_date = matches!(sort, Sort::Newest | Sort::Oldest);
                let key = |row: &Row| {
                    let (created, updated) = (time(&row.entry.created_at), time(&row.entry.updated_at));
                    let (known, value) = if by_date { (created.is_some(), created.unwrap_or_default()) } else { (measured(row), size(row)) };
                    (known, value, updated.or(created).unwrap_or_default())
                };
                let mut keyed: Vec<_> = rows.drain(..).map(|row| (key(&row), row)).collect();
                keyed.sort_by(|(a, _), (b, _)| {
                    let value = if matches!(sort, Sort::Newest | Sort::Largest) { b.1.cmp(&a.1) } else { a.1.cmp(&b.1) };
                    b.0.cmp(&a.0).then(value).then(b.2.cmp(&a.2))
                });
                rows.extend(keyed.into_iter().map(|(_, row)| row));
            }
        }
    }
}

/// Authors and labels of the listed rows, the most frequent first.
pub fn facets(rows: &[Row]) -> (Vec<String>, Vec<String>) {
    let rank = |names: &mut dyn Iterator<Item = &String>| {
        let mut counts: Vec<(String, usize)> = vec![];
        for name in names {
            match counts.iter_mut().find(|(held, _)| held.eq_ignore_ascii_case(name)) {
                Some(held) => held.1 += 1,
                None => counts.push((name.clone(), 1)),
            }
        }
        counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())).then(Ordering::Equal));
        counts.into_iter().map(|(name, _)| name).collect()
    };
    (rank(&mut rows.iter().filter_map(|row| row.entry.author.as_ref()).map(|author| &author.login)), rank(&mut rows.iter().flat_map(|row| &row.entry.labels).map(|label| &label.name)))
}
