//! Order keys and the sorting of each section. Keys are strings of a-z compared as plain text; a
//! smaller one sorts higher, and one that starts with `0` sorts above all others.
use super::ListThread;
use std::{cmp::Ordering, collections::HashMap};

const DIGITS: u32 = 26;
const TOP_TIER: &str = "0";

fn is_valid(key: &str) -> bool {
    let key = key.strip_prefix(TOP_TIER).unwrap_or(key);
    // A key that ends in the smallest digit leaves no room above it, so nothing writes one.
    !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_lowercase()) && !key.ends_with('a')
}

/// Halfway between two keys read as fractions. An empty one is the open end on its side.
fn middle(a: &[u8], b: &[u8]) -> String {
    let digit = |key: &[u8], at: usize| key.get(at).copied().unwrap_or(b'a');
    let shared = (0..b.len()).take_while(|&at| digit(a, at) == b[at]).count();
    if shared > 0 {
        return String::from_utf8_lossy(&b[..shared]).into_owned() + &middle(a.get(shared..).unwrap_or_default(), &b[shared..]);
    }
    let low = u32::from(digit(a, 0) - b'a');
    let high = b.first().map_or(DIGITS, |first| u32::from(first - b'a'));
    let letter = |digit: u32| char::from(b'a' + digit as u8);
    if high - low > 1 {
        return letter((low + high).div_ceil(2)).to_string();
    }
    if b.len() > 1 {
        return char::from(b[0]).to_string();
    }
    format!("{}{}", letter(low), middle(a.get(1..).unwrap_or_default(), b""))
}

/// A key between two others; `None` stands for the top or bottom. None if one of them is damaged or
/// they are out of order.
pub fn key_between(before: Option<&str>, after: Option<&str>) -> Option<String> {
    let (a, b) = (before.unwrap_or_default(), after.unwrap_or_default());
    if !a.is_empty() && !is_valid(a) || !b.is_empty() && (!is_valid(b) || a >= b) {
        return None;
    }
    let rest = |key: &str| key.get(1..).unwrap_or_default().to_owned();
    Some(match () {
        _ if b.starts_with(TOP_TIER) => format!("0{}", middle(rest(a).as_bytes(), rest(b).as_bytes())),
        _ if a.starts_with(TOP_TIER) => format!("0{}", middle(rest(a).as_bytes(), b"")),
        _ => middle(a.as_bytes(), b.as_bytes()),
    })
}

/// The key for a thread pinned now, above all pinned ones.
pub fn top_of_pins<'a>(threads: impl IntoIterator<Item = &'a ListThread>) -> Option<String> {
    let keys = threads.into_iter().filter(|thread| thread.is_pinned() && !thread.archived).filter_map(|thread| thread.pin_key.as_deref());
    key_between(None, keys.min())
}

pub(super) fn spread_keys(count: usize) -> Vec<String> {
    let (mut width, mut space) = (2, 676f64);
    while space <= (count as f64 + 1.) * 2. {
        width += 1;
        space *= 26.;
    }
    let step = space / (count as f64 + 1.);
    let key = |at: usize| {
        let mut value = (step * (at as f64 + 1.) + 0.5).floor() as u64;
        if value.is_multiple_of(26) {
            value += 1;
        }
        let mut letters = vec![b'a'; width];
        for letter in letters.iter_mut().rev() {
            *letter = b'a' + (value % 26) as u8;
            value /= 26;
        }
        String::from_utf8_lossy(&letters).into_owned()
    };
    (0..count).map(key).collect()
}

/// The key of an active thread that nobody moved: newest first, above every moved one.
pub fn active_order_key_at(at: i64) -> String {
    let most = 26i64.pow(10) - 1;
    let mut left = most - at.clamp(0, most);
    let mut letters = [b'a'; 10];
    for letter in letters.iter_mut().rev() {
        *letter = b'a' + (left % 26) as u8;
        left /= 26;
    }
    format!("0{}n", String::from_utf8_lossy(&letters))
}

/// Orders names and ids as browsers do: punctuation, digits, letters, and case only as a tie-break.
pub fn compare(a: &str, b: &str) -> Ordering {
    let rank = |c: char| {
        const MARKS: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
        let class = if c.is_whitespace() { 0 } else if c.is_alphabetic() { 3 } else if c.is_numeric() { 2 } else { 1 };
        (class, MARKS.find(c).unwrap_or(MARKS.len()), plain(c))
    };
    let case = |text: &str| text.chars().map(char::is_uppercase).collect::<Vec<_>>();
    a.chars().map(rank).cmp(b.chars().map(rank)).then_with(|| a.to_lowercase().cmp(&b.to_lowercase())).then_with(|| case(a).cmp(&case(b)))
}

/// A Latin letter without its accent, in lower case.
fn plain(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        c => c,
    }
}

pub(super) fn by_identity(a: &ListThread, b: &ListThread) -> Ordering {
    compare(a.id(), b.id()).then_with(|| compare(a.environment(), b.environment()))
}

/// How a mode places active threads.
pub(super) trait Placing {
    fn key(&self, thread: &ListThread) -> String;
    /// The place a user gave the thread, if it still holds after `since`.
    fn arranged(&self, thread: &ListThread, since: i64) -> Option<String>;
    /// When a group's first thread last came back, as it was when the group formed.
    fn origin(&self, _: &ListThread, _formed_at: Option<i64>) -> i64 {
        0
    }
}

pub(super) struct ByCreation;
impl Placing for ByCreation {
    fn key(&self, thread: &ListThread) -> String {
        thread.active_key.clone().unwrap_or_else(|| active_order_key_at(anchor(thread)))
    }
    fn arranged(&self, thread: &ListThread, _: i64) -> Option<String> {
        thread.active_key.clone()
    }
}

fn anchor(thread: &ListThread) -> i64 {
    thread.created_at.max(thread.unsettled_at.unwrap_or(0))
}

/// Keys that hold each group at its first member's place. A member without its own key lists below
/// those created or moved before it was created. `context` adds members in other sections, so one
/// that leaves does not move the rest.
fn member_keys<'a>(
    threads: &[&'a ListThread],
    context: &[&'a ListThread],
    own: impl Fn(&ListThread, Option<Option<i64>>) -> Option<String>,
    first: impl Fn(&ListThread, Option<i64>) -> Option<String>,
    own_at: impl Fn(&ListThread) -> i64,
) -> HashMap<&'a str, Option<String>> {
    let mut keys = HashMap::new();
    if threads.iter().all(|thread| thread.group.is_none()) {
        return keys;
    }
    let listed: HashMap<&str, &ListThread> = threads.iter().filter(|thread| thread.group.is_some()).map(|thread| (&*thread.key, *thread)).collect();
    let others = context.iter().filter(|thread| thread.group.is_some() && !thread.archived && !listed.contains_key(&*thread.key));
    let mut groups: HashMap<&str, Vec<&'a ListThread>> = HashMap::new();
    for &thread in threads.iter().chain(others) {
        if let Some(group) = thread.group_id() {
            groups.entry(group).or_default().push(thread);
        }
    }
    for members in groups.values_mut() {
        if !members.iter().any(|member| listed.contains_key(&*member.key)) {
            continue;
        }
        members.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| by_identity(a, b)));
        let formed_at = members.get(1).map(|second| second.created_at);
        let own_keys: Vec<Option<String>> =
            members.iter().enumerate().map(|(at, member)| own(member, (at == 0).then_some(formed_at))).collect();
        let moved: Vec<(&str, i64)> = members.iter().zip(&own_keys).filter_map(|(member, key)| Some((key.as_deref()?, own_at(member)))).collect();
        let first_place = own_keys[0].clone().or_else(|| first(members[0], formed_at));
        let mut floor = first_place.clone();
        if own_keys[0].is_some() {
            floor = moved.iter().map(|(key, _)| (*key).to_owned()).chain(floor).min();
        }
        for (at, member) in members.iter().enumerate() {
            let mut key = if at == 0 { first_place.clone() } else { own_keys[at].clone() };
            if key.is_none() {
                let above = moved.iter().filter(|(_, moved_at)| *moved_at < member.created_at).map(|(key, _)| *key).max();
                let base = above.max(floor.as_deref());
                // `n` leaves room on both sides for a later drop.
                key = base.map(|base| format!("{base}n"));
                floor.clone_from(&key);
            }
            if listed.contains_key(&*member.key) {
                keys.insert(&*member.key, key);
            }
        }
    }
    keys
}

/// The keys active threads sort by. A group stays where its first thread is, whatever its members
/// do. A drag plans with the same keys.
pub(super) fn active_keys<'a>(threads: &[&'a ListThread], context: &[&'a ListThread], placing: &impl Placing) -> HashMap<&'a str, String> {
    let placed_at = |thread: &ListThread, formed: Option<Option<i64>>| anchor(thread).max(formed.map_or(0, |formed_at| placing.origin(thread, formed_at)));
    let arranged = |thread: &ListThread, formed: Option<Option<i64>>| placing.arranged(thread, placed_at(thread, formed));
    let members = member_keys(
        threads,
        context,
        arranged,
        |thread, formed_at| arranged(thread, Some(formed_at)).or_else(|| Some(active_order_key_at(placed_at(thread, Some(formed_at))))),
        |thread| thread.active_order_at.unwrap_or(i64::MIN),
    );
    let key = |thread: &ListThread| members.get(&*thread.key).cloned().flatten().unwrap_or_else(|| placing.key(thread));
    threads.iter().map(|thread| (&*thread.key, key(thread))).collect()
}

pub(super) fn sort_active<'a>(threads: &mut Vec<&'a ListThread>, context: &[&'a ListThread], placing: &impl Placing) {
    let mut keys = active_keys(threads, context, placing);
    let mut keyed: Vec<_> = threads.drain(..).map(|thread| (keys.remove(&*thread.key).unwrap_or_default(), thread)).collect();
    keyed.sort_by(|(a, left), (b, right)| a.cmp(b).then_with(|| by_identity(left, right)));
    threads.extend(keyed.into_iter().map(|(_, thread)| thread));
}

/// Pinned threads: moved ones by key, then the rest newest first, a group's members oldest first.
pub(super) fn sort_pinned(threads: &mut [&ListThread]) {
    let own = |thread: &ListThread| thread.pin_key.clone();
    let members = member_keys(threads, threads, |thread, _| own(thread), |thread, _| own(thread), |_| i64::MIN);
    let keys: HashMap<&str, Option<String>> =
        threads.iter().map(|thread| (&*thread.key, members.get(&*thread.key).cloned().unwrap_or_else(|| own(thread)))).collect();
    let mut oldest: HashMap<&str, i64> = HashMap::new();
    for thread in threads.iter().filter(|thread| keys[&*thread.key].is_none()) {
        if let Some(group) = thread.group_id() {
            let at = oldest.entry(group).or_insert(thread.created_at);
            *at = (*at).min(thread.created_at);
        }
    }
    let place = |thread: &ListThread| thread.group_id().map_or(thread.created_at, |group| oldest[group]);
    threads.sort_by(|a, b| match (&keys[&*a.key], &keys[&*b.key]) {
        (Some(left), Some(right)) => left.cmp(right).then_with(|| by_identity(a, b)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => place(b)
            .cmp(&place(a))
            .then_with(|| compare(a.group_id().unwrap_or_default(), b.group_id().unwrap_or_default()))
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| by_identity(a, b)),
    });
}

/// By the user's latest message.
pub(super) fn sort_sent(threads: &mut [&ListThread]) {
    let at = |thread: &ListThread| {
        let sent = thread.authored_at.unwrap_or_else(|| thread.run.as_ref().and_then(|run| run.requested_at));
        thread.created_at.max(sent.unwrap_or(0))
    };
    threads.sort_by(|a, b| at(b).cmp(&at(a)).then_with(|| by_identity(a, b)));
}

/// In the order the server pages them.
pub(super) fn sort_settled(threads: &mut [&ListThread]) {
    let at = |thread: &ListThread| thread.settled_at.unwrap_or_else(|| thread.activity_at());
    threads.sort_by(|a, b| at(b).cmp(&at(a)).then_with(|| a.id().cmp(b.id())));
}

/// The keys to write so `moved` lands where `ids` puts it. Rows out of sight keep theirs.
pub(super) fn reorder(
    ids: &[&str],
    keys: &HashMap<String, Option<String>>,
    moved: &str,
    writable: &dyn Fn(&str) -> bool,
    top: Option<&str>,
) -> Vec<(String, String)> {
    let Some(at) = ids.iter().position(|id| *id == moved) else { return vec![] };
    let key_of = |id: &str| keys.get(id).and_then(|key| key.as_deref());
    let reserved: Vec<&str> = keys.iter().filter(|(id, _)| !ids.contains(&id.as_str())).filter_map(|(_, key)| key.as_deref()).collect();
    let between = |before: Option<&str>, after: Option<&str>| {
        let lower = match (before, top) {
            (None, Some(top)) if after.is_none_or(|after| top < after) => Some(top),
            _ => before,
        };
        let mut key = key_between(lower, after);
        while let Some(taken) = key.as_deref().filter(|key| reserved.contains(key)) {
            key = key_between(Some(taken), after);
        }
        key
    };
    let before = at.checked_sub(1).map(|at| key_of(ids[at]));
    let after = ids.get(at + 1).map(|id| key_of(id));
    if before != Some(None)
        && after != Some(None)
        && let Some(key) = between(before.flatten(), after.flatten())
    {
        return vec![(moved.to_owned(), key)];
    }
    // Environments choose keys on their own, so two rows can hold the same one. Only the smaller
    // side of such a tie moves.
    if let (Some(Some(tied)), Some(Some(other))) = (before, after)
        && tied == other
    {
        let (mut left, mut right) = (at - 1, at + 1);
        while left > 0 && key_of(ids[left - 1]) == Some(tied) {
            left -= 1;
        }
        while right + 1 < ids.len() && key_of(ids[right + 1]) == Some(tied) {
            right += 1;
        }
        let mut sides = [(left, at), (at, right)];
        if right - at < at - left {
            sides.reverse();
        }
        for (start, end) in sides {
            let mut lower = start.checked_sub(1).and_then(|at| key_of(ids[at])).map(str::to_owned);
            let upper = ids.get(end + 1).and_then(|id| key_of(id));
            let mut writes = Vec::new();
            for id in &ids[start..=end] {
                let Some(key) = Some(id).filter(|id| writable(id)).and_then(|_| between(lower.as_deref(), upper)) else { break };
                writes.push(((*id).to_owned(), key.clone()));
                lower = Some(key);
            }
            if writes.len() == end - start + 1 {
                return writes;
            }
        }
    }
    let fresh = spread_keys(ids.len() + reserved.len()).into_iter().filter(|key| !reserved.contains(&key.as_str()));
    ids.iter().zip(fresh).filter(|(id, key)| key_of(id) != Some(key)).map(|(id, key)| ((*id).to_owned(), key)).collect()
}
