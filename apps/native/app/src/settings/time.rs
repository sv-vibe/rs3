//! Times as people read them, in this device's time zone.
use jiff::{Timestamp, tz::TimeZone};
use serde_json::Value;

pub fn parse(value: &Value) -> Option<Timestamp> {
    value.as_str()?.parse().ok()
}

/// "24 Dec 2026, 16:05".
pub fn absolute(at: Timestamp) -> String {
    let format = if Timestamp::now().to_zoned(TimeZone::system()).year() == at.to_zoned(TimeZone::system()).year() { "%-d %b, %H:%M" } else { "%-d %b %Y, %H:%M" };
    at.to_zoned(TimeZone::system()).strftime(format).to_string()
}

fn span(seconds: i64) -> String {
    let (count, unit) = match seconds.max(0) {
        seconds if seconds < 60 => return "less than a minute".into(),
        seconds if seconds < 3600 => (seconds / 60, "minute"),
        seconds if seconds < 86_400 => (seconds / 3600, "hour"),
        seconds => (seconds / 86_400, "day"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// "3 hours ago", or "in 2 days".
pub fn relative(at: Timestamp) -> String {
    let seconds = at.as_second() - Timestamp::now().as_second();
    if seconds > 0 { format!("in {}", span(seconds)) } else { format!("{} ago", span(-seconds)) }
}

/// Text of a time field, or a dash.
pub fn ago(value: &Value) -> String {
    parse(value).map_or("–".into(), relative)
}

pub fn bytes(count: f64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut size = count.max(0.);
    let mut unit = 0;
    while size >= 1024. && unit + 1 < units.len() {
        size /= 1024.;
        unit += 1;
    }
    if unit == 0 || size >= 100. { format!("{size:.0} {}", units[unit]) } else { format!("{size:.1} {}", units[unit]) }
}
