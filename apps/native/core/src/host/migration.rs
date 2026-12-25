//! Reads the server's own words about a running database upgrade, as `databaseMigrationLog.ts` does.
const STARTED: &str = "Running database migrations";
const STEP: &str = "Upgrading database";
const FINISHED: &str = "Migrations ran successfully";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub current: u32,
    pub total: u32,
    pub is_long: bool,
}

/// Whether the end of the output shows an upgrade that has not finished.
pub fn is_running(output: &str) -> bool {
    output.rfind(STARTED).max(output.rfind(STEP)) > output.rfind(FINISHED)
}

pub fn progress(output: &str, previous: Option<Progress>) -> Option<Progress> {
    if !is_running(output) {
        return previous.filter(|_| !output.contains(FINISHED));
    }
    let step = output.rfind(STEP).filter(|step| output.rfind(STARTED).is_none_or(|start| *step >= start))?;
    let line = output[step..].lines().next().unwrap_or_default();
    parse(line).or(previous)
}

fn parse(line: &str) -> Option<Progress> {
    let (numbers, is_long) = match line.strip_prefix("Upgrading database (").and_then(|rest| rest.split_once(')')) {
        Some((inner, _)) => (inner.strip_suffix(", long step").unwrap_or(inner), inner.ends_with(", long step")),
        // A structured log writes `progress="3 of 12"` or `"progress": "3 of 12"`.
        None => {
            let after = line.split_once("progress")?.1.trim_start_matches(['"', ':', '=', ' ']);
            (after.split('"').next()?, false)
        }
    };
    let (current, total) = numbers.split_once(" of ")?;
    let (current, total) = (current.parse().ok()?, total.parse().ok()?);
    (current > 0 && current <= total).then_some(Progress { current, total, is_long })
}

#[test]
fn an_upgrade_reads_as_in_the_original() {
    let previous = Progress { current: 1, total: 3, is_long: false };
    for case in super::expected("migrations").as_array().unwrap() {
        let log = case[0].as_str().unwrap();
        let number = |name: &str| case[1][name].as_u64().map(|number| number as u32);
        let expected = number("current").map(|current| Progress { current, total: number("total").unwrap(), is_long: case[1]["long"] == true });
        assert_eq!(progress(log, Some(previous)), expected, "{log}");
        assert_eq!(is_running(log), case[2] == true, "{log}");
    }
}
