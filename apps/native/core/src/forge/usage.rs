//! Adds up token usage from several servers, as `usageMerge.ts` does. Servers on one machine read
//! the same files, so each source counts once.
use rs3_wire::generated::{UsageBucket as Bucket, UsageProviderKind as Provider, UsageSource as Source, UsageSourceFingerprint as Fingerprint, UsageSourceStatus as Status, UsageSummary as Summary, UsageTokenTotals as Tokens};
use std::collections::{BTreeMap, HashMap, HashSet};

const CONTRACT: f64 = 7.;
const COMPATIBLE_SINCE: f64 = 4.;

#[derive(Clone, Debug)]
pub struct Answer {
    pub environment: String,
    pub label: String,
    pub summary: Summary,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sum {
    pub tokens: i64,
    pub records: i64,
    pub sessions: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub provider: Provider,
    pub model: String,
    pub tokens: Tokens,
    pub records: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Merged {
    pub tokens: Option<Tokens>,
    pub records: i64,
    pub sessions: i64,
    /// The most used first.
    pub providers: Vec<(Provider, Sum)>,
    pub models: Vec<Model>,
    /// By day, and by the start of each hour: tokens of each provider.
    pub daily: BTreeMap<String, Vec<(Provider, i64)>>,
    pub hourly: BTreeMap<String, Vec<(Provider, i64)>>,
    /// Environments whose server is too old, and those that are newer than this build.
    pub behind: Vec<String>,
    pub ahead: Vec<String>,
}

pub fn total(tokens: &Tokens) -> i64 {
    tokens.uncached_input_tokens + tokens.cached_input_tokens + tokens.cache_creation_tokens + tokens.output_tokens
}

fn add(sum: &mut Tokens, more: &Tokens) {
    sum.uncached_input_tokens += more.uncached_input_tokens;
    sum.cached_input_tokens += more.cached_input_tokens;
    sum.cache_creation_tokens += more.cache_creation_tokens;
    sum.output_tokens += more.output_tokens;
    sum.reasoning_tokens += more.reasoning_tokens;
}

fn zero() -> Tokens {
    Tokens { cache_creation_tokens: 0, cached_input_tokens: 0, output_tokens: 0, reasoning_tokens: 0, uncached_input_tokens: 0 }
}

fn own_key(fingerprint: &Fingerprint) -> String {
    [&fingerprint.host_id, fingerprint.provider.as_str(), &fingerprint.resolved_home_path, &fingerprint.volume_id].join(" ")
}

/// Which source a fingerprint names: two paths with one physical id are one source.
#[derive(Default)]
struct Identities(HashMap<String, String>);

impl Identities {
    fn root(&self, key: &str) -> String {
        let mut key = key;
        while let Some(next) = self.0.get(key).filter(|next| *next != key) {
            key = next;
        }
        key.to_owned()
    }

    fn learn(&mut self, fingerprint: &Fingerprint) {
        let Some(physical) = &fingerprint.physical_source_id else { return };
        let (own, physical) = (self.root(&own_key(fingerprint)), self.root(&format!("\0{}\0{physical}", fingerprint.provider.as_str())));
        if own != physical {
            self.0.insert(own, physical);
        }
    }

    fn of(&self, fingerprint: &Fingerprint) -> String {
        self.root(&own_key(fingerprint))
    }
}

fn of_source<'a>(summary: &'a Summary, source: &'a Source) -> impl Iterator<Item = (usize, &'a Bucket)> {
    let only = summary.sources.iter().filter(|other| other.fingerprint.provider == source.fingerprint.provider).count() == 1;
    summary.buckets.iter().enumerate().filter(move |(_, bucket)| {
        bucket.provider == source.fingerprint.provider && bucket.source_path.as_ref().map_or(only, |path| *path == source.fingerprint.resolved_home_path)
    })
}

type Cell<'a> = (&'a str, Option<&'a str>, &'a str, &'a str);

fn cell(bucket: &Bucket) -> Cell<'_> {
    (&bucket.day, bucket.hour_start.as_deref(), bucket.provider.as_str(), &bucket.model)
}

fn read_at(answer: &Answer) -> i64 {
    super::list::time(&answer.summary.read_at).unwrap_or(0)
}

pub fn merge(answers: &[Answer]) -> Merged {
    let mut merged = Merged::default();
    let mut current: Vec<&Answer> = vec![];
    for answer in answers {
        match answer.summary.contract_version.0 {
            version if version < COMPATIBLE_SINCE => merged.behind.push(answer.environment.clone()),
            version if version > CONTRACT => merged.ahead.push(answer.environment.clone()),
            _ => current.push(answer),
        }
    }
    let mut identities = Identities::default();
    current.iter().flat_map(|answer| answer.summary.sources.iter()).for_each(|source| identities.learn(&source.fingerprint));

    // The newest complete reading of a source speaks for it.
    let mut newest = current.clone();
    newest.sort_by(|a, b| read_at(b).cmp(&read_at(a)).then_with(|| a.environment.cmp(&b.environment)));
    let mut owners: HashMap<String, (&Answer, usize)> = HashMap::new();
    let mut sessions: HashMap<String, i64> = HashMap::new();
    for status in [Status::Ok, Status::Partial, Status::Failed] {
        for answer in &newest {
            for (index, source) in answer.summary.sources.iter().enumerate().filter(|(_, source)| source.status == status) {
                let key = identities.of(&source.fingerprint);
                if !owners.contains_key(&key) {
                    sessions.insert(key.clone(), source.distinct_sessions);
                    owners.insert(key, (answer, index));
                }
            }
        }
    }
    // A newer partial reading only adds the cells the complete one does not have.
    let mut seen: HashMap<String, HashSet<Cell>> = HashMap::new();
    let mut extra: HashMap<&str, HashSet<usize>> = HashMap::new();
    for answer in &newest {
        for source in answer.summary.sources.iter().filter(|source| source.status == Status::Partial) {
            let key = identities.of(&source.fingerprint);
            let Some((owner, place)) = owners.get(&key) else { continue };
            let owned = &owner.summary.sources[*place];
            if owned.status != Status::Ok || read_at(answer) <= read_at(owner) || answer.summary.model_filter != owner.summary.model_filter {
                continue;
            }
            let seen = seen.entry(key.clone()).or_insert_with(|| of_source(&owner.summary, owned).map(|(_, bucket)| cell(bucket)).collect());
            let added: Vec<usize> = of_source(&answer.summary, source).filter(|(_, bucket)| seen.insert(cell(bucket))).map(|(index, _)| index).collect();
            if !added.is_empty() {
                extra.entry(&answer.environment).or_default().extend(added);
                let count = sessions.entry(key).or_default();
                *count = source.distinct_sessions.max(*count);
            }
        }
    }

    for answer in current {
        let mut providers: HashSet<&Provider> = HashSet::new();
        let mut paths: HashSet<(&Provider, &str)> = HashSet::new();
        for (index, source) in answer.summary.sources.iter().enumerate().filter(|(_, source)| source.status != Status::Missing) {
            let key = identities.of(&source.fingerprint);
            if !owners.get(&key).is_some_and(|(owner, place)| std::ptr::eq(*owner, answer) && *place == index) {
                continue;
            }
            let provider = &source.fingerprint.provider;
            providers.insert(provider);
            paths.insert((provider, &source.fingerprint.resolved_home_path));
            let count = sessions.get(&key).copied().unwrap_or(source.distinct_sessions);
            merged.sessions += count;
            if count > 0 {
                sum(&mut merged.providers, provider).sessions += count;
            }
        }
        let extra = extra.get(answer.environment.as_str());
        let counted = answer.summary.buckets.iter().enumerate().filter(|(index, bucket)| {
            extra.is_some_and(|extra| extra.contains(index)) || bucket.source_path.as_ref().map_or(providers.contains(&bucket.provider), |path| paths.contains(&(&bucket.provider, path.as_str())))
        });
        for (_, bucket) in counted {
            let tokens = total(&bucket.totals);
            add(merged.tokens.get_or_insert_with(zero), &bucket.totals);
            merged.records += bucket.records;
            let provider = sum(&mut merged.providers, &bucket.provider);
            (provider.tokens, provider.records) = (provider.tokens + tokens, provider.records + bucket.records);
            let place = merged.models.iter().position(|held| held.provider == bucket.provider && held.model == bucket.model);
            let place = place.unwrap_or_else(|| {
                merged.models.push(Model { provider: bucket.provider.clone(), model: bucket.model.clone(), tokens: zero(), records: 0 });
                merged.models.len() - 1
            });
            let model = &mut merged.models[place];
            add(&mut model.tokens, &bucket.totals);
            model.records += bucket.records;
            count(merged.daily.entry(bucket.day.clone()).or_default(), &bucket.provider, tokens);
            if let Some(hour) = &bucket.hour_start {
                count(merged.hourly.entry(hour.clone()).or_default(), &bucket.provider, tokens);
            }
        }
    }
    merged.providers.sort_by_key(|(_, sum)| -sum.tokens);
    merged.models.sort_by_key(|model| -total(&model.tokens));
    merged
}

fn sum<'a>(sums: &'a mut Vec<(Provider, Sum)>, provider: &Provider) -> &'a mut Sum {
    let place = sums.iter().position(|(held, _)| held == provider).unwrap_or_else(|| {
        sums.push((provider.clone(), Sum::default()));
        sums.len() - 1
    });
    &mut sums[place].1
}

fn count(counts: &mut Vec<(Provider, i64)>, provider: &Provider, tokens: i64) {
    match counts.iter_mut().find(|(held, _)| held == provider) {
        Some(held) => held.1 += tokens,
        None => counts.push((provider.clone(), tokens)),
    }
}

/// The last 24 hours, or the last days including today, in this computer's time zone: the input of
/// a request, and the starts of the hours or the days it covers.
pub fn window(days: i64) -> (serde_json::Value, Vec<String>) {
    use jiff::{Span, Timestamp, tz::TimeZone};
    let zone = TimeZone::system();
    let zone = if zone.iana_name().is_some() { zone } else { TimeZone::UTC };
    let name = zone.iana_name().unwrap_or("UTC").to_owned();
    let now = Timestamp::now();
    let day = |at: Timestamp| at.to_zoned_datetime(zone.clone()).date();
    if days <= 1 {
        let until = Timestamp::from_second(now.as_second().div_euclid(60) * 60).unwrap_or(now);
        let since = until - Span::new().hours(24);
        let hours = (0..24).map(|hour| format!("{:.3}", since + Span::new().hours(hour))).collect();
        return (serde_json::json!({ "sinceDay": day(since).to_string(), "untilDay": day(until).to_string(), "timeZone": name, "resolution": "hour", "sinceTime": format!("{since:.3}"), "untilTime": format!("{until:.3}") }), hours);
    }
    let today = day(now);
    let all: Vec<String> = (0..days).rev().filter_map(|back| today.checked_sub(Span::new().days(back)).ok()).map(|day| day.to_string()).collect();
    (serde_json::json!({ "sinceDay": all.first(), "untilDay": today.to_string(), "timeZone": name, "resolution": "day" }), all)
}

/// `2026-12-24` as `Dec 24`, and the start of an hour as its local time.
pub fn period(start: &str) -> String {
    if let Ok(at) = start.parse::<jiff::Timestamp>() {
        return at.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%H:%M").to_string();
    }
    start.parse::<jiff::civil::Date>().map_or_else(|_| start.to_owned(), |day| day.strftime("%b %-d").to_string())
}

/// `1234567` as `1.23M`.
pub fn tokens(value: i64) -> String {
    let abs = value.unsigned_abs() as f64;
    if abs < 1e3 {
        return value.to_string();
    }
    let mut unit = 0;
    while abs / 1e3f64.powi(unit + 1) >= 999.5 && unit < 3 {
        unit += 1;
    }
    let scaled = abs / 1e3f64.powi(unit + 1);
    let digits = if scaled >= 100. { 0 } else if scaled >= 10. { 1 } else { 2 };
    let text = format!("{scaled:.digits$}");
    let text = text.strip_suffix(&format!(".{}", "0".repeat(digits))).unwrap_or(&text);
    format!("{}{text}{}", if value < 0 { "-" } else { "" }, ["K", "M", "B", "T"][unit as usize])
}

pub fn percent(share: f64) -> String {
    match share * 100. {
        percent if percent > 0. && percent < 0.1 => "<0.1%".into(),
        percent if percent < 100. && percent > 99.9 => ">99.9%".into(),
        percent => format!("{percent:.1}%"),
    }
}
