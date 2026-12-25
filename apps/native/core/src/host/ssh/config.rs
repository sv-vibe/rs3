//! Lists the hosts the user's SSH files name, as `packages/ssh/src/config.ts` does. Only the
//! configuration and `known_hosts` are read, never a key.
use std::{collections::{BTreeMap, HashSet}, fs, io, path::{Path, PathBuf}};

#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    pub alias: String,
    pub hostname: String,
    pub port: Option<u16>,
    /// From `known_hosts` rather than the configuration.
    pub is_visited: bool,
}

/// One line as OpenSSH splits it. Arguments are `None` where a quote stays open.
#[derive(Debug, PartialEq)]
struct Line {
    directive: String,
    arguments: Option<Vec<String>>,
}

fn parse_line(line: &str) -> Option<Line> {
    let line = line.trim_end_matches([' ', '\t', '\r', '\x0c']).trim_start_matches([' ', '\t', '\r']);
    let end = line.find([' ', '\t', '\r', '=']).unwrap_or(line.len());
    let (directive, rest) = line.split_at(end);
    if directive.is_empty() {
        return None;
    }
    let rest = rest.trim_start_matches([' ', '\t', '\r']);
    let rest: Vec<char> = rest.strip_prefix('=').unwrap_or(rest).trim_start_matches([' ', '\t', '\r']).chars().collect();
    let (mut arguments, mut token, mut quote) = (Vec::new(), None::<String>, None);
    let mut at = 0;
    while at < rest.len() {
        let (char, next) = (rest[at], rest.get(at + 1).copied());
        if char == '\\' && (matches!(next, Some('"' | '\'' | '\\')) || quote.is_none() && next == Some(' ')) {
            token.get_or_insert_default().extend(next);
            at += 1;
        } else if quote.is_some() {
            if quote == Some(char) { quote = None } else { token.get_or_insert_default().push(char) }
        } else if matches!(char, '"' | '\'') {
            quote = Some(char);
            token.get_or_insert_default();
        } else if matches!(char, ' ' | '\t') {
            arguments.extend(token.take());
        } else if char == '#' && token.is_none() {
            break;
        } else {
            token.get_or_insert_default().push(char);
        }
        at += 1;
    }
    let directive = directive.to_lowercase();
    if quote.is_some() {
        return Some(Line { directive, arguments: None });
    }
    arguments.extend(token);
    Some(Line { directive, arguments: Some(arguments) })
}

/// Works on bytes, like OpenSSH: `?` takes one of them.
fn matches_glob(pattern: &[u8], value: &[u8]) -> bool {
    match (pattern, value) {
        ([], []) => true,
        ([b'*', rest @ ..], _) => (0..=value.len()).any(|skipped| matches_glob(rest, &value[skipped..])),
        ([b'?', pattern @ ..], [_, value @ ..]) => matches_glob(pattern, value),
        ([wanted, pattern @ ..], [found, value @ ..]) => wanted == found && matches_glob(pattern, value),
        _ => false,
    }
}

fn has_wildcard(text: &str) -> bool {
    text.contains(['*', '?'])
}

fn is_pattern(text: &str) -> bool {
    has_wildcard(text) || text.starts_with('!')
}

fn is_out_of_reach(error: &io::Error) -> bool {
    #[cfg(unix)]
    if error.raw_os_error() == Some(libc::ELOOP) {
        return true;
    }
    matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied)
}

fn expand(pattern: &Path) -> io::Result<Vec<PathBuf>> {
    let text = pattern.to_string_lossy();
    let (Some(folder), Some(name)) = (pattern.parent(), pattern.file_name()) else { return Ok(vec![pattern.into()]) };
    if !has_wildcard(&text) {
        return Ok(vec![pattern.into()]);
    }
    let name = name.to_string_lossy();
    let mut found = Vec::new();
    for folder in expand(folder)? {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if is_out_of_reach(&error) || error.kind() == io::ErrorKind::NotADirectory => continue,
            Err(error) => return Err(error),
        };
        for entry in entries.flatten() {
            let entry_name = entry.file_name();
            let entry_name = entry_name.to_string_lossy();
            if !(entry_name.starts_with('.') && !name.starts_with('.')) && matches_glob(name.as_bytes(), entry_name.as_bytes()) {
                found.push(entry.path());
            }
        }
    }
    found.sort();
    Ok(found)
}

/// `None` where nobody can tell without running `ssh`.
type Condition = Option<Vec<String>>;

struct Rule {
    conditions: Vec<Condition>,
    /// `None` for an include that may set anything.
    directive: Option<&'static str>,
    value: Option<String>,
}

fn applies(alias: &str, patterns: &[String]) -> bool {
    let mut matched = false;
    for pattern in patterns {
        let (negated, pattern) = pattern.strip_prefix('!').map_or((false, pattern.as_str()), |pattern| (true, pattern));
        if matches_glob(pattern.as_bytes(), alias.as_bytes()) {
            if negated {
                return false;
            }
            matched = true;
        }
    }
    matched
}

enum Value {
    Unset,
    Unclear,
    Set(String),
}

fn value(alias: &str, directive: &str, rules: &[Rule]) -> Value {
    let fits = |rule: &&Rule| rule.directive.is_none_or(|set| set == directive) && rule.conditions.iter().flatten().all(|patterns| applies(alias, patterns));
    // SSH takes the first value; an unclear one hides those after it.
    match rules.iter().find(fits) {
        None => Value::Unset,
        Some(rule) if rule.conditions.contains(&None) => Value::Unclear,
        Some(rule) => rule.value.clone().map_or(Value::Unclear, Value::Set),
    }
}

fn hostname(alias: &str, rules: &[Rule]) -> Option<String> {
    let Value::Set(name) = value(alias, "hostname", rules) else { return None };
    let expanded = name.replace("%h", alias);
    (!name.replace("%h", "").contains('%') && !name.contains('$')).then_some(expanded)
}

struct Reader<'a> {
    home: &'a Path,
    seen: HashSet<PathBuf>,
    aliases: Vec<String>,
    rules: Vec<Rule>,
}

impl Reader<'_> {
    fn read(&mut self, file: &Path, inherited: &[Condition]) -> io::Result<()> {
        if !self.seen.insert(file.into()) {
            // Read once, but never trusted to say the same in another place.
            self.rules.push(Rule { conditions: inherited.to_vec(), directive: None, value: None });
            return Ok(());
        }
        let text = match fs::metadata(file) {
            Ok(kind) if !kind.is_dir() => String::from_utf8_lossy(&fs::read(file)?).into_owned(),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {
                self.seen.remove(file);
                return Ok(());
            }
        };
        let mut condition: Condition = Some(vec!["*".into()]);
        for Line { directive, arguments } in text.lines().filter_map(parse_line) {
            let conditions: Vec<_> = inherited.iter().cloned().chain([condition.clone()]).collect();
            let only = |arguments: Option<Vec<String>>| arguments.and_then(|mut arguments| (arguments.len() == 1).then(|| arguments.remove(0)));
            match directive.as_str() {
                "host" => {
                    self.aliases.extend(arguments.iter().flatten().filter(|alias| !alias.is_empty() && !is_pattern(alias)).cloned());
                    condition = arguments;
                }
                "match" => condition = None,
                "hostname" => self.rules.push(Rule { conditions, directive: Some("hostname"), value: only(arguments) }),
                "port" => {
                    let port = only(arguments).and_then(|port| port.parse::<u16>().ok()).filter(|&port| port > 0);
                    self.rules.push(Rule { conditions, directive: Some("port"), value: port.map(|port| port.to_string()) });
                }
                "include" => {
                    let unclear = |conditions: &[Condition]| Rule { conditions: conditions.to_vec(), directive: None, value: None };
                    let Some(patterns) = arguments else {
                        self.rules.push(unclear(&conditions));
                        continue;
                    };
                    for pattern in patterns {
                        let below_home = pattern.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']));
                        if pattern.contains(['%', '[']) || pattern.contains("${") || pattern.starts_with('~') && below_home.is_none() {
                            self.rules.push(unclear(&conditions));
                            continue;
                        }
                        let path = match below_home {
                            Some(rest) => self.home.join(rest.trim_start_matches(['/', '\\'])),
                            None => self.home.join(".ssh").join(&pattern),
                        };
                        for included in expand(&path)? {
                            self.read(&included, &conditions)?;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn known_hosts(text: &str) -> Vec<(String, Option<u16>)> {
    let mut hosts = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let names = match line.strip_prefix("@cert-authority") {
            Some(rest) if rest.starts_with([' ', '\t']) => rest.split_whitespace().next(),
            _ => line.split_whitespace().next(),
        };
        let Some(names) = names.filter(|names| !names.starts_with(['|', '@'])) else { continue };
        for name in names.split(',').map(str::trim) {
            let host = match name.strip_prefix('[').and_then(|rest| rest.split_once("]:")) {
                Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => match port.parse::<u16>() {
                    Ok(port @ 1..) => (host.to_owned(), Some(port)),
                    _ => continue,
                },
                // One colon parts a port that says nothing; several belong to an IPv6 address.
                _ => (name.split_once(':').filter(|(_, rest)| !rest.contains(':')).map_or(name, |(host, _)| host).to_owned(), None),
            };
            if !host.0.trim().is_empty() && !is_pattern(&host.0) && !hosts.contains(&host) {
                hosts.push(host);
            }
        }
    }
    hosts.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()).then(a.1.cmp(&b.1)));
    hosts
}

/// The hosts in `~/.ssh/config` with its includes, then those in `known_hosts` it does not cover.
pub fn hosts(home: &Path) -> io::Result<Vec<Host>> {
    let folder = home.join(".ssh");
    let mut reader = Reader { home, seen: HashSet::new(), aliases: Vec::new(), rules: Vec::new() };
    reader.read(&folder.join("config"), &[])?;
    let mut found = BTreeMap::new();
    let (mut names, mut destinations) = (HashSet::new(), HashSet::new());
    for alias in &reader.aliases {
        let hostname = hostname(alias, &reader.rules);
        // `None` stands for a port only `ssh` knows, which covers all of them.
        let port = match value(alias, "port", &reader.rules) {
            Value::Unset => Some(22),
            Value::Unclear => None,
            Value::Set(port) => port.parse().ok(),
        };
        for name in [Some(alias), hostname.as_ref()].into_iter().flatten() {
            names.insert(name.to_lowercase());
            destinations.insert((name.to_lowercase(), port));
        }
        let host = Host { alias: alias.clone(), hostname: hostname.unwrap_or_else(|| alias.clone()), port: None, is_visited: false };
        found.insert((alias.to_lowercase(), alias.clone(), None), host);
    }
    let known = match fs::read(folder.join("known_hosts")) {
        Ok(text) => known_hosts(&String::from_utf8_lossy(&text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    for (hostname, port) in known {
        let name = hostname.to_lowercase();
        let is_covered = match port {
            None => names.contains(&name),
            Some(_) => destinations.contains(&(name.clone(), port)) || destinations.contains(&(name.clone(), None)),
        };
        if !is_covered {
            found.insert((name, hostname.clone(), port), Host { alias: hostname.clone(), hostname, port, is_visited: true });
        }
    }
    Ok(found.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_split_as_in_the_original() {
        for case in crate::host::expected("configLines").as_array().unwrap() {
            let expected = case[1].as_object().map(|line| Line {
                directive: line["directive"].as_str().unwrap().into(),
                arguments: line["args"].as_array().map(|words| words.iter().map(|word| word.as_str().unwrap().into()).collect()),
            });
            assert_eq!(parse_line(case[0].as_str().unwrap()), expected, "{}", case[0]);
        }
    }

    #[test]
    fn known_hosts_read_as_in_the_original() {
        let case = crate::host::expected("knownHosts");
        let expected: Vec<_> = case[1].as_array().unwrap().iter().map(|host| (host["hostname"].as_str().unwrap().to_owned(), host["port"].as_u64().map(|port| port as u16))).collect();
        assert_eq!(known_hosts(case[0].as_str().unwrap()), expected);
    }

    #[test]
    fn includes_and_patterns_decide_what_an_alias_means() {
        let home = std::env::temp_dir().join(format!("rs3-ssh-config-{}", std::process::id()));
        fs::create_dir_all(home.join(".ssh/conf.d")).unwrap();
        fs::write(home.join(".ssh/config"), "Include conf.d/*.conf\nHost dev\n  HostName 10.0.0.9\nHost box *.lan\n  HostName %h.example\n  Port 2222\nMatch user x\n  HostName other\nHost late\n  HostName late.example\n").unwrap();
        fs::write(home.join(".ssh/conf.d/a.conf"), "Host dev\n HostName 10.0.0.1\n").unwrap();
        fs::write(home.join(".ssh/known_hosts"), "10.0.0.1 k\n[box.example]:2222 k\n[box.example]:22 k\nfree k\n").unwrap();
        let listed: Vec<_> = hosts(&home).unwrap().into_iter().map(|host| (host.alias, host.hostname, host.port)).collect();
        let row = |alias: &str, hostname: &str, port| (alias.to_owned(), hostname.to_owned(), port);
        // The Match block may set any host's name before the last block does.
        assert_eq!(listed, [row("box", "box.example", None), row("box.example", "box.example", Some(22)), row("dev", "10.0.0.1", None), row("free", "free", None), row("late", "late", None)]);
        fs::remove_dir_all(home).unwrap();
    }
}
