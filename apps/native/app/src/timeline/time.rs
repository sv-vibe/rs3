//! Moments as the reader's clock shows them.
use jiff::{Timestamp, Zoned, tz::TimeZone};

fn local(at: i64) -> Option<Zoned> {
    Some(Timestamp::from_millisecond(at).ok()?.to_zoned(TimeZone::system()))
}

/// `14:32:05`.
pub fn clock(at: i64) -> String {
    local(at).map_or(String::new(), |at| at.strftime("%H:%M:%S").to_string())
}

/// `14:32` today, then `yesterday at 14:32`, then with the date.
pub fn short(at: i64) -> String {
    let (Some(at), now) = (local(at), Zoned::now()) else { return String::new() };
    let time = at.strftime("%H:%M");
    match at.date().until(now.date()).map_or(0, |span| span.get_days()) {
        ..=0 => time.to_string(),
        1 => format!("yesterday at {time}"),
        _ if at.year() == now.year() => format!("{} {time}", at.strftime("%b %-d")),
        _ => format!("{} {time}", at.strftime("%b %-d, %Y")),
    }
}

pub fn full(at: i64) -> String {
    local(at).map_or(String::new(), |at| at.strftime("%A, %B %-d, %Y at %H:%M:%S").to_string())
}

/// A moment still to come, with its zone so it cannot be misread.
pub fn upcoming(at: i64) -> String {
    let Some(at) = local(at) else { return String::new() };
    let format = if at.date() == Zoned::now().date() { "%H:%M (%Z)" } else { "%b %-d, %H:%M (%Z)" };
    at.strftime(format).to_string()
}

/// `7s`, `3m` or `1h 5m`.
pub fn running(millis: i64) -> String {
    let seconds = millis.max(0) / 1000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        _ => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_day_before_is_yesterday() {
        let day = 86_400_000;
        let now = jiff::Timestamp::now().as_millisecond();
        assert!(super::short(now - day).starts_with("yesterday"));
        assert!(!super::short(now - 40 * day).contains("yesterday"));
    }
}
