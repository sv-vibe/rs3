//! Places in an agent's response that a message quotes or replies to. Follows `assistantCitations.ts` and the
//! response records of `composerContextRecords.ts`. Offsets count UTF-16 units of the text with its white space folded.
use crate::state::{Projection, Row};
use rs3_wire::generated::OrchestrationV2TurnItem as TurnItem;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{borrow::Cow, collections::HashMap, ops::Range};

pub const MAX_TEXT: usize = 8_000;
pub const MAX_COMMENT: usize = 8_000;
const MAX_ID: usize = 4_096;
/// How much of the text on either side tells the quote from others like it.
const AROUND: usize = 32;
/// How much of a response a reply carries: enough to recognize it.
const OPENING: usize = 300;
const PREFIX: &str = "rs3-citation://v1/";
const OPEN: &str = "[Assistant quote](";
const MAX_HREF: usize = 9 * (MAX_TEXT + MAX_COMMENT + 3 * MAX_ID + 2 * AROUND) + 1_000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Citation {
    pub version: u8,
    pub environment_id: String,
    pub thread_id: String,
    pub message_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub start: u64,
    pub end: u64,
    pub prefix: String,
    pub suffix: String,
}

/// JavaScript's idea of white space.
fn is_space(c: char) -> bool {
    c != '\u{85}' && c.is_whitespace() || c == '\u{feff}'
}

pub fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        let space = is_space(c);
        if !space { out.push(c) } else if !in_space { out.push(' ') }
        in_space = space;
    }
    out
}

/// As many whole characters as fit.
fn within(text: &str, limit: usize) -> &str {
    let mut used = 0;
    let end = text.char_indices().find(|(_, c)| { used += c.len_utf16(); used > limit }).map_or(text.len(), |(at, _)| at);
    &text[..end]
}

fn ending(text: &str, limit: usize) -> &str {
    let mut used = 0;
    let start = text.char_indices().rev().take_while(|(_, c)| { used += c.len_utf16(); used <= limit }).last().map_or(text.len(), |(at, _)| at);
    &text[start..]
}

impl Citation {
    /// Quotes a byte range of a response's text. None when it holds only white space.
    pub fn new(text: &str, range: Range<usize>, environment: &str, thread: &str, message: &str) -> Option<Self> {
        let quote = &text[range.clone()];
        if quote.chars().all(is_space) {
            return None;
        }
        let folded = fold(text);
        let (mut start, end) = (fold(&text[..range.start]), fold(&text[..range.end]));
        if start.ends_with(' ') && quote.starts_with(is_space) {
            start.pop();
        }
        Some(Self {
            version: 1,
            environment_id: environment.into(),
            thread_id: thread.into(),
            message_id: message.into(),
            text: quote.into(),
            comment: None,
            start: units(&start) as u64,
            end: units(&end) as u64,
            prefix: ending(&start, AROUND).into(),
            suffix: within(&folded[end.len()..], AROUND).into(),
        })
    }

    /// The start of a response, for a reply to it.
    pub fn opening(text: &str, environment: &str, thread: &str, message: &str) -> Option<Self> {
        let start = text.len() - text.trim_start_matches(is_space).len();
        let whole = text[start..].trim_end_matches(is_space);
        Self::new(text, start..start + within(whole, OPENING).len(), environment, thread, message)
    }

    /// Where the quote is in the response's text now, in bytes. None when it is gone, or is there more than once with
    /// nothing around it to tell which is meant.
    pub fn find(&self, text: &str) -> Option<Range<usize>> {
        let (folded, quote, prefix, suffix) = (fold(text), fold(&self.text), fold(&self.prefix), fold(&self.suffix));
        if quote.trim().is_empty() {
            return None;
        }
        let (mut fitting, mut all) = (vec![], vec![]);
        let mut from = 0;
        while let Some(start) = folded[from..].find(&quote).map(|at| from + at) {
            let range = start..start + quote.len();
            if folded[..start].ends_with(&prefix) && folded[range.end..].starts_with(&suffix) {
                fitting.push(range.clone());
            }
            all.push(range);
            from = start + folded[start..].chars().next().map_or(1, char::len_utf8);
        }
        let found = match (&fitting[..], &all[..]) {
            ([one], _) | ([], [one]) => one.clone(),
            _ => return None,
        };
        Some(unfold(text, found.start)..unfold(text, found.end))
    }

    pub fn with_comment(mut self, comment: &str) -> Self {
        self.comment = Some(comment.trim_matches(is_space).to_owned()).filter(|comment| !comment.is_empty());
        self
    }

    pub fn label(&self) -> String {
        let comment = self.comment.as_deref().map(|comment| comment.trim_matches(is_space)).filter(|comment| !comment.is_empty());
        let preview = fold(comment.unwrap_or(&self.text));
        if units(&preview) <= 64 { preview } else { format!("{}…", within(&preview, 64)) }
    }

    pub fn href(&self) -> String {
        let id = |id: &str| percent(id, "-_.~", false);
        let value = |text: &str| percent(text, "*-._", true);
        let comment = self.comment.as_ref().map(|comment| format!("&comment={}", value(comment))).unwrap_or_default();
        format!(
            "{PREFIX}{}/{}/{}?text={}&start={}&end={}&prefix={}&suffix={}{comment}",
            id(&self.environment_id), id(&self.thread_id), id(&self.message_id), value(&self.text), self.start, self.end, value(&self.prefix), value(&self.suffix),
        )
    }

    pub fn markdown(&self) -> String {
        format!("{OPEN}{})", self.href())
    }

    pub fn parse(href: &str) -> Option<Self> {
        let (path, query) = href.strip_prefix(PREFIX).filter(|_| href.len() <= MAX_HREF && !href.contains('#'))?.split_once('?')?;
        let ids: Vec<String> = path.split('/').map(|part| String::from_utf8(bytes(part, false)?).ok()).collect::<Option<_>>()?;
        let [environment, thread, message] = &ids[..] else { return None };
        let mut held: [Option<String>; 6] = Default::default();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let slot = &mut held[["text", "start", "end", "prefix", "suffix", "comment"].iter().position(|known| *known == key)?];
            if slot.replace(String::from_utf8_lossy(&bytes(value, true)?).into_owned()).is_some() {
                return None;
            }
        }
        let [text, start, end, prefix, suffix, comment] = held;
        let number = |text: Option<String>| text.filter(|text| (1..=16).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit()))?.parse().ok();
        let citation = Self {
            version: 1,
            environment_id: environment.clone(),
            thread_id: thread.clone(),
            message_id: message.clone(),
            text: text?,
            comment,
            start: number(start)?,
            end: number(end)?,
            prefix: prefix?,
            suffix: suffix?,
        };
        citation.is_valid().then_some(citation)
    }

    /// Whether the server takes it.
    pub fn is_valid(&self) -> bool {
        let is_id = |id: &String| !id.is_empty() && id.trim_matches(is_space) == id && units(id) <= MAX_ID;
        [&self.environment_id, &self.thread_id, &self.message_id].into_iter().all(is_id)
            && !self.text.chars().all(is_space)
            && units(&self.text) <= MAX_TEXT
            && self.comment.as_ref().is_none_or(|comment| units(comment) <= MAX_COMMENT)
            && [&self.prefix, &self.suffix].into_iter().all(|text| units(text) <= AROUND)
            && self.end > self.start
            && self.end < 1 << 53
    }
}

/// A place in the folded text as one in the text itself, both in bytes.
fn unfold(text: &str, place: usize) -> usize {
    let (mut folded, mut in_space) = (0, false);
    for (at, c) in text.char_indices() {
        let space = is_space(c);
        if folded == place && !(space && in_space) {
            return at;
        }
        folded += if !space { c.len_utf8() } else if in_space { 0 } else { 1 };
        in_space = space;
    }
    text.len()
}

fn percent(text: &str, plain: &str, plus: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b' ' if plus => out.push('+'),
            byte if byte.is_ascii_alphanumeric() || plain.as_bytes().contains(&byte) => out.push(byte as char),
            byte => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Undoes [`percent`]. A stray `%` stands for itself in a query and spoils a path.
fn bytes(text: &str, is_query: bool) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let hex = || u8::from_str_radix(std::str::from_utf8(after.get(..2)?).ok().filter(|hex| !hex.starts_with('+'))?, 16).ok();
        (rest, _) = match first {
            b'%' => match hex() {
                Some(byte) => (&after[2..], out.push(byte)),
                None if is_query => (after, out.push(b'%')),
                None => return None,
            },
            b'+' if is_query => (after, out.push(b' ')),
            byte => (after, out.push(*byte)),
        };
    }
    Some(out)
}

/// The quotes in a message, with where they stand.
pub fn quotes(text: &str) -> Vec<(Range<usize>, Citation)> {
    let mut found = vec![];
    let mut from = 0;
    while let Some(start) = text[from..].find(OPEN).map(|at| from + at) {
        from = start + OPEN.len();
        let end = text[from..].find(|c| c == ')' || is_space(c)).map(|at| from + at).filter(|end| text.as_bytes()[*end] == b')');
        if let Some((end, citation)) = end.and_then(|end| Some((end, Citation::parse(&text[from..end])?))) {
            found.push((start..end + 1, citation));
            from = end + 1;
        }
    }
    found
}

/// A message as it reads where nothing but words fits.
pub fn plain(text: &str) -> Cow<'_, str> {
    let quotes = quotes(text);
    if quotes.is_empty() {
        return text.into();
    }
    let (mut out, mut from) = (String::new(), 0);
    for (range, quote) in quotes {
        out.push_str(&text[from..range.start]);
        out.push_str(&quote.text);
        if let Some(comment) = &quote.comment {
            out.push_str(&format!("\nComment: {comment}"));
        }
        from = range.end;
    }
    (out + &text[from..]).into()
}

// Replies.

/// A subagent whose results a response reported on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reported {
    pub thread: String,
    pub title: String,
    pub environment: Option<String>,
}

fn clean(label: &str, limit: usize) -> String {
    let words = fold(&label.replace(['[', ']', '\\', '\r', '\n'], " "));
    let cut = within(words.trim_matches(is_space), limit).trim_end_matches(is_space);
    if cut.is_empty() { "response".into() } else { cut.into() }
}

/// One id per response, so replying to it again names the same record.
fn record_id(message: &str) -> String {
    let id = format!("response_{message}");
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if id.len() <= 128 && id.chars().all(is_plain) {
        return id;
    }
    let mut slug = String::new();
    for c in id.chars() {
        if is_plain(c) { slug.push(c) } else if !slug.ends_with('\0') { slug.push('\0') }
    }
    let slug: String = slug.replace('\0', "-").trim_matches('-').chars().take(48).collect();
    let units: Vec<u16> = id.encode_utf16().collect();
    let hash = |seed: u32, units: &mut dyn Iterator<Item = &u16>| units.fold(seed, |hash, unit| (hash ^ u32::from(*unit)).wrapping_mul(0x0100_0193));
    format!("{}-{:08x}{:08x}", if slug.is_empty() { "ctx" } else { &slug }, hash(0x811c_9dc5, &mut units.iter()), hash(0x9dc5_811c, &mut units.iter().rev()))
}

/// The `ResponseContextRecord` of a reply.
pub fn reply(citation: &Citation, item: &str, subagents: &[Reported]) -> Value {
    let mut record = json!({
        "version": 1, "kind": "response", "contextId": record_id(&citation.message_id), "label": clean(within(&citation.text, 64), 200),
        "citation": citation, "itemId": item,
    });
    if !subagents.is_empty() {
        let one = |subagent: &Reported| {
            let mut one = json!({ "threadId": subagent.thread, "title": clean(&subagent.title, 200) });
            if let Some(environment) = &subagent.environment {
                one["environmentId"] = environment.as_str().into();
            }
            one
        };
        record["subagents"] = subagents.iter().take(20).map(one).collect();
    }
    record
}

/// How a message names a record.
pub fn reference(record: &Value) -> String {
    let text = |key: &str| record[key].as_str().unwrap_or_default();
    format!("[{}](rs3-context://v1/{}/{})", text("label"), text("kind"), text("contextId"))
}

pub fn replied(record: &Value) -> Option<Citation> {
    Citation::deserialize(&record["citation"]).ok()
}

/// Who a reply is about, when the response reported on subagents.
pub fn titles(record: &Value) -> Option<String> {
    let titles: Vec<&str> = record["subagents"].as_array()?.iter().filter_map(|subagent| subagent["title"].as_str()).collect();
    Some(titles.join(", "))
}

/// Takes the reference to a reply out of a message, with the space after it: the id and what is left.
pub fn without_reply(text: &str) -> Option<(String, String)> {
    const REPLY: &str = "](rs3-context://v1/response/";
    let at = text.find(REPLY)?;
    let start = text[..at].rfind('[')?;
    let from = at + REPLY.len();
    let end = from + text[from..].find(')')?;
    let rest = &text[end + 1..];
    Some((text[from..end].to_owned(), format!("{}{}", &text[..start], rest.strip_prefix(' ').unwrap_or(rest))))
}

/// A reply in a sent message.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Replied {
    pub id: String,
    pub label: String,
    pub titles: Option<String>,
    pub citation: Citation,
}

impl Replied {
    pub fn read(record: &Value) -> Option<Self> {
        let text = |key: &str| record[key].as_str().map(str::to_owned);
        (record["kind"] == "response").then(|| Some(Self { id: text("contextId")?, label: text("label")?, titles: titles(record), citation: replied(record)? }))?
    }
}

/// A message without its references: records and quotes read as their labels.
pub fn preview(text: &str) -> String {
    let (mut out, mut from) = (String::new(), 0);
    for (range, quote) in quotes(text) {
        out.push_str(&text[from..range.start]);
        out.push_str(&quote.label());
        from = range.end;
    }
    out.push_str(&text[from..]);
    const RECORD: &str = "](rs3-context://v1/";
    let mut from = 0;
    while let Some(at) = out[from..].find(RECORD).map(|at| from + at) {
        let (start, end) = (out[..at].rfind('[').filter(|start| *start >= from), out[at..].find(')').map(|end| at + end));
        let (Some(start), Some(end)) = (start, end) else {
            from = at + RECORD.len();
            continue;
        };
        let label = out[start + 1..at].to_owned();
        let start = start - usize::from(out[..start].ends_with('!'));
        out.replace_range(start..=end, &label);
        from = start + label.len();
    }
    out
}

/// The subagents whose results a response reported on, by what came in right before it, some without a title.
/// Follows `readResponseSubagents`.
pub fn reported(projection: &Projection, item: &str) -> Vec<Reported> {
    let mut by_task: HashMap<&str, Reported> = HashMap::new();
    let mut local: HashMap<&str, Reported> = HashMap::new();
    let launched = projection.rows.iter().filter_map(|row| if let TurnItem::Subagent(held) = &*row.item { Some((&held.subagent_id, &held.child_thread_id, &held.remote_child, "")) } else { None });
    let known = projection.subagents.iter().map(|held| (&held.id, &held.child_thread_id, &held.remote_child, held.title.as_deref().unwrap_or_default()));
    for (task, child, remote, title) in launched.chain(known) {
        if let Some(child) = child {
            let one = Reported { thread: child.clone(), title: title.into(), environment: None };
            by_task.insert(task, one.clone());
            local.insert(child, one);
        } else if let Some(remote) = remote {
            let title = if title.is_empty() { remote.title.as_deref().unwrap_or_default() } else { title };
            by_task.insert(task, Reported { thread: remote.thread_id.clone(), title: title.into(), environment: Some(remote.environment_id.clone()) });
        }
    }
    let is_input = |row: &&Row| matches!(&*row.item, TurnItem::UserMessage(_) | TurnItem::Notification(_));
    let end = projection.rows.iter().position(|row| row.source_item_id == item).unwrap_or(0);
    let inputs = projection.rows[..end].iter().rev().skip_while(|row| !is_input(row)).take_while(is_input);
    let mut found: Vec<Reported> = vec![];
    let mut add = |one: Option<Reported>| {
        if let Some(one) = one.filter(|one| !found.iter().any(|held| held.thread == one.thread && held.environment == one.environment)) {
            found.push(one);
        }
    };
    for row in inputs {
        match &*row.item {
            TurnItem::Notification(notice) => {
                let source = serde_json::to_value(&notice.source).unwrap_or_default();
                if let Some(child) = source["childThreadId"].as_str() {
                    add(Some(local.get(child).cloned().unwrap_or_else(|| Reported { thread: child.into(), ..Default::default() })));
                }
                source["taskIds"].as_array().into_iter().flatten().filter_map(Value::as_str).for_each(|task| add(by_task.get(task).cloned()));
            }
            TurnItem::UserMessage(sent) => {
                let message = projection.messages.iter().find(|message| message.id == sent.message_id);
                let tasks = message.and_then(|message| message.delegated_completion.as_ref()).map(|done| &done.task_ids);
                tasks.into_iter().flatten().for_each(|task| add(by_task.get(task.as_str()).cloned()));
                add(sent.sender_thread_id.as_ref().and_then(|sender| local.get(sender.as_str()).cloned()));
            }
            _ => {}
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A place in UTF-16 units as one in bytes.
    fn byte(text: &str, place: &Value) -> usize {
        within(text, place.as_u64().unwrap() as usize).len()
    }

    /// `conformance/cite.mjs` made `cite.json` with the web app's own code.
    #[test]
    fn quotes_and_replies_read_as_on_the_web() {
        let cases: Value = serde_json::from_str(include_str!("cite.json")).unwrap();
        let of = |name: &str| cases[name].as_array().unwrap().clone();
        for case in of("selectors") {
            let text = case["text"].as_str().unwrap();
            let id = |at: usize| case["ref"][at].as_str().unwrap();
            let made = Citation::new(text, byte(text, &case["start"])..byte(text, &case["end"]), id(0), id(1), id(2)).map(|made| made.with_comment(case["comment"].as_str().unwrap_or_default()));
            assert_eq!(json!(made), case["whole"], "{text:?}");
            let Some(made) = made else { continue };
            assert_eq!((made.href().as_str(), made.label().as_str()), (case["href"].as_str().unwrap(), case["label"].as_str().unwrap()));
            let later = case["later"].as_str().unwrap();
            let place = made.find(later).map(|range| [fold(&later[..range.start]), fold(&later[range])]);
            assert_eq!(json!(place), case["place"], "{:?} in {later:?}", made.text);
        }
        for case in of("hrefs") {
            assert_eq!(json!(Citation::parse(case[0].as_str().unwrap())), case[1], "{}", case[0]);
        }
        for case in of("messages") {
            let text = case[0].as_str().unwrap();
            let found: Vec<_> = quotes(text).into_iter().map(|(range, quote)| json!([text[range], quote])).collect();
            assert_eq!((json!(found), &*plain(text)), (case[1].clone(), case[2].as_str().unwrap()));
        }
        for case in of("openings") {
            let made = Citation::opening(case[0].as_str().unwrap(), "env", "th", case[1].as_str().unwrap_or_default());
            let subagents = case[2].as_array().into_iter().flatten().map(|one| Reported { thread: one["threadId"].as_str().unwrap().into(), title: one["title"].as_str().unwrap().into(), environment: one["environmentId"].as_str().map(Into::into) });
            let record = made.map(|made| reply(&made, "item", &subagents.collect::<Vec<_>>()));
            assert_eq!(record.unwrap_or_default(), case[3], "{}", case[0]);
        }
    }
}
