//! Snoozed threads: when they come back, and the times the menu offers.
use super::{ListThread, RunState};
use jiff::{SignedDuration, Timestamp, ToSpan as _, ZonedDateTime as Zoned, civil};
use serde_json::Value;

/// 9999-12-31T23:59:59Z: until woken by hand.
pub const FOREVER: i64 = 253_402_300_799_000;
/// How long a message counts as about to start a turn.
const START_GRACE: i64 = 2 * 60 * 1000;
const MINUTE: i64 = 60_000;

fn is_starting(thread: &ListThread, now: i64) -> bool {
    if matches!(thread.runtime, Some(RunState::Preparing | RunState::Queued | RunState::Starting)) {
        return true;
    }
    let Some(sent) = thread.message_at.filter(|sent| (now - sent).abs() <= START_GRACE) else { return false };
    thread.run.as_ref().is_none_or(|run| [run.requested_at, run.started_at, run.completed_at].into_iter().flatten().all(|at| at < sent))
}

pub fn can_snooze(thread: &ListThread, now: i64) -> bool {
    !(thread.approval || thread.signs_in || thread.child_request.is_some() || is_starting(thread, now))
}

/// When its latest failure was, or `Some(None)` for one without a date.
fn failed_at(thread: &ListThread) -> Option<Option<i64>> {
    (thread.runtime == Some(RunState::Failed)).then(|| match &thread.run {
        Some(run) if run.state == RunState::Failed => run.completed_at,
        _ => Some(thread.updated_at),
    })
}

/// Only something the user has to answer, or a new failure, ends a snooze early. A thread that
/// merely finished its work stays away.
fn needs_user(thread: &ListThread) -> bool {
    let is_new = |at: Option<i64>| thread.snoozed_at.is_none_or(|snoozed| at.is_some_and(|at| at > snoozed));
    thread.approval
        || thread.signs_in
        || thread.child_request.is_some()
        || thread.question && (thread.question_at.is_none() || is_new(thread.question_at))
        || failed_at(thread).is_some_and(is_new)
}

pub fn is_snoozed(thread: &ListThread, now: i64) -> bool {
    thread.snoozed_until.is_some_and(|until| until > now) && !needs_user(thread)
}

/// When a snooze ended, if one did.
pub fn woke_at(thread: &ListThread, now: i64) -> Option<i64> {
    let until = thread.snoozed_until?;
    if !needs_user(thread) {
        return (until <= now).then_some(until);
    }
    let failed = failed_at(thread).flatten().filter(|at| thread.snoozed_at.is_none_or(|snoozed| *at > snoozed));
    let asked = thread.question_at.filter(|at| thread.snoozed_at.is_some_and(|snoozed| *at > snoozed));
    failed.max(asked).or(thread.runtime.map(|_| thread.updated_at)).or(thread.snoozed_at)
}

/// A line of the snooze menu, as the server's settings hold it.
#[derive(Clone, Debug, PartialEq)]
pub enum PresetRule {
    After { minutes: i64 },
    At { day: Day, hour: i8, minute: i8 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Day {
    Today,
    Tomorrow,
    /// Days after Sunday.
    Weekday(i8),
}

const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

pub fn default_presets() -> Vec<PresetRule> {
    let at = |day, hour| PresetRule::At { day, hour, minute: 0 };
    let after = |minutes| PresetRule::After { minutes };
    vec![after(60), after(180), at(Day::Today, 18), at(Day::Tomorrow, 9), at(Day::Weekday(1), 9)]
}

/// Reads `snoozePresets` of the server's settings.
pub fn read_presets(settings: &Value) -> Vec<PresetRule> {
    let Some(rules) = settings["snoozePresets"].as_array() else { return default_presets() };
    let read = |rule: &Value| {
        if rule["kind"] == "after" {
            return Some(PresetRule::After { minutes: rule["minutes"].as_i64()? });
        }
        let day = match rule["day"].as_str()? {
            "today" => Day::Today,
            "tomorrow" => Day::Tomorrow,
            day => Day::Weekday(WEEKDAYS.iter().position(|name| name.eq_ignore_ascii_case(day))? as i8),
        };
        let (hour, minute) = rule["time"].as_str()?.split_once(':')?;
        Some(PresetRule::At { day, hour: hour.parse().ok()?, minute: minute.parse().ok()? })
    };
    rules.iter().filter_map(read).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub label: String,
    pub when: String,
    pub until: i64,
    /// Counts from the moment it is picked, not from when the menu opened.
    pub minutes: Option<i64>,
}

fn after(minutes: i64) -> String {
    let (count, unit) = match minutes {
        _ if minutes % 1440 == 0 => (minutes / 1440, "day"),
        _ if minutes % 60 == 0 => (minutes / 60, "hour"),
        _ => (minutes, "minute"),
    };
    format!("In {count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// A local time that comes twice when clocks go back means the first, or the second once the first
/// has passed.
fn next(time: civil::DateTime, now: &Zoned) -> Option<Zoned> {
    let zone = now.time_zone();
    let first = time.to_zoned_datetime(zone.clone()).ok()?;
    if first > *now {
        return Some(first);
    }
    let second = zone.to_ambiguous_zoned_datetime(time).later().ok()?;
    Some(if second.datetime() == time && second > *now { second } else { first })
}

pub fn resolve(rule: &PresetRule, now: &Zoned) -> Option<Preset> {
    resolve_clock(rule, now, true)
}

fn resolve_clock(rule: &PresetRule, now: &Zoned, clock24: bool) -> Option<Preset> {
    let (wake, label, names_day) = match rule {
        PresetRule::After { minutes } => (now.checked_add(SignedDuration::from_mins(*minutes)).ok()?, after(*minutes), false),
        PresetRule::At { day, hour, minute } => {
            let days = match day {
                Day::Today => 0,
                Day::Tomorrow => 1,
                Day::Weekday(day) => match (day - now.weekday().to_sunday_zero_offset()).rem_euclid(7) {
                    0 => 7,
                    days => days,
                },
            };
            let date = now.date().checked_add(i64::from(days).days()).ok()?;
            let wake = next(date.to_datetime(civil::Time::new(*hour, *minute, 0, 0).ok()?), now).filter(|wake| wake > now)?;
            let label = match (days, day) {
                (0, _) if *hour < 12 => "This morning".into(),
                (0, _) if *hour < 17 => "This afternoon".into(),
                (0, _) => "This evening".into(),
                (1, _) => "Tomorrow".into(),
                (_, Day::Weekday(1)) => "Next week".into(),
                (7, Day::Weekday(day)) => format!("Next {}", WEEKDAYS[*day as usize]),
                (_, Day::Weekday(day)) => WEEKDAYS[*day as usize].into(),
                _ => String::new(),
            };
            (wake, label, days <= 1 || *day != Day::Weekday(1))
        }
    };
    let week_out = now.date().checked_add(7.days()).ok()?;
    let format = match () {
        _ if names_day || wake.date() == now.date() => "%H:%M",
        _ if wake.date() < week_out => "%a %H:%M",
        _ if wake.year() == now.year() => "%b %-d %H:%M",
        _ => "%b %-d, %Y %H:%M",
    };
    let format = if clock24 { format.to_owned() } else { format.replace("%H:%M", "%-I:%M %p") };
    let minutes = if let PresetRule::After { minutes } = rule { Some(*minutes) } else { None };
    Some(Preset { label, when: wake.strftime(&format).to_string(), until: wake.timestamp().as_millisecond(), minutes })
}

/// The menu: soonest first, one line for each minute.
pub fn presets(rules: &[PresetRule], now: &Zoned) -> Vec<Preset> {
    clock_presets(rules, now, true)
}

pub fn clock_presets(rules: &[PresetRule], now: &Zoned, clock24: bool) -> Vec<Preset> {
    let mut presets: Vec<Preset> = rules.iter().filter_map(|rule| resolve_clock(rule, now, clock24)).collect();
    presets.sort_by_key(|preset| preset.until / MINUTE);
    presets.dedup_by_key(|preset| preset.until / MINUTE);
    presets.push(Preset { label: "Indefinitely".into(), when: String::new(), until: FOREVER, minutes: None });
    presets
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Unit {
    Minutes,
    #[default]
    Hours,
    Days,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CustomSnooze {
    /// `2026-12-24` and `18:00`, local time.
    Until { date: String, time: String },
    For { amount: String, unit: Unit },
}

/// When a time typed by hand is, or none if it makes no sense or has passed.
pub fn custom(input: &CustomSnooze, now: &Zoned) -> Option<i64> {
    let until = match input {
        CustomSnooze::For { amount, unit } => {
            let amount: f64 = amount.trim().replacen(',', ".", 1).parse().ok().filter(|amount: &f64| amount.is_finite() && *amount > 0.)?;
            let unit = match unit {
                Unit::Minutes => MINUTE,
                Unit::Hours => 60 * MINUTE,
                Unit::Days => 1440 * MINUTE,
            };
            now.timestamp().as_millisecond() + (amount * unit as f64) as i64
        }
        CustomSnooze::Until { date, time } => {
            let digits = |text: &str, form: &str| {
                text.len() == form.len() && text.bytes().zip(form.bytes()).all(|(byte, form)| if form == b'0' { byte.is_ascii_digit() } else { byte == form })
            };
            if !digits(date, "0000-00-00") || !digits(time, "00:00") {
                return None;
            }
            let typed = civil::DateTime::strptime("%Y-%m-%d %H:%M", format!("{date} {time}")).ok()?;
            // A time that clocks skip comes back as another one.
            next(typed, now).filter(|wake| wake.datetime() == typed)?.timestamp().as_millisecond()
        }
    };
    (until > now.timestamp().as_millisecond() && until < FOREVER && Timestamp::from_millisecond(until).is_ok()).then_some(until)
}

/// How long until a snoozed thread comes back, as its row shows it.
pub fn wake_label(until: i64, now: i64) -> String {
    if until >= FOREVER {
        return "∞".into();
    }
    if until <= now {
        return "now".into();
    }
    match (until.div_euclid(MINUTE) - now.div_euclid(MINUTE)).max(1) {
        minutes @ ..60 => format!("{minutes}m"),
        minutes @ 60..1440 => format!("{}h", (minutes as u64).div_ceil(60)),
        minutes => format!("{}d", (minutes as u64).div_ceil(1440)),
    }
}
