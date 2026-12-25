//! Finds addresses and file paths in a line of output, as `links.ts` of the web terminal does.
//!
//! A pattern that has to know which tool printed the line does not belong here.
use fancy_regex::{Captures, Regex};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Url,
    Path,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub kind: Kind,
    pub text: String,
    /// Bytes of the line.
    pub start: usize,
    pub end: usize,
}

struct Patterns {
    url: Regex,
    file_url: Regex,
    path: Regex,
    quoted: Regex,
    spaced: Regex,
    position: Regex,
    url_position: Regex,
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| {
    // Persian and other scripts join letters with zero-width characters.
    const WORD: &str = r"\p{L}\p{M}\p{N}_\u{200C}\u{200D}";
    let first = format!(r"[{WORD}.~@$+\-]");
    let start = format!(r"(?<![{WORD}.~@$+\-/\\])");
    // Folders such as `[id]` and `(home)` are part of a path; `a.ts[4]` and `a.ts(3,7)` are not.
    let route = format!(r"(?:\[{{1,2}}[{WORD}.\-]+\]{{1,2}}(?=[{WORD}./\\\-])|\([{WORD}.\-]+\)(?=[/\\]))");
    let part = format!(r"(?:[{WORD}.~@$+\-#=%]|{route})");
    let position = r"(?::[0-9]+){0,2}";
    let regex = |pattern: String| Regex::new(&pattern).expect("constant");
    Patterns {
        url: regex(format!(r"(?i)https?://(?:[{WORD}\-.~:/?#@!$&*+,;=%]|\([^\s()]*\)|\[[^\s\[\]]*\])+(?<![.,:;!?*])")),
        file_url: regex(r#"(?i)file://[^\s"'`<>()]+(?<![.,:;!?*])"#.into()),
        path: regex(format!(
            r"{start}({route})?(?:(?:[A-Za-z]:|{first}+)?(?:[/\\]{part}+)+(?:(?<!\.)|(?<=[/\\]\.)|(?<=[/\\]\.\.))|{first}*\.\p{{L}}[{WORD}]*(?=:[0-9]|\([0-9]+[,:)]|[,:]?(?: on)? line [0-9])){position}"
        )),
        quoted: regex(format!(r#"(?<![{WORD}])(["'`])((?:(?!\1).)*?(?:[/\\](?:(?!\1).)*|\.\p{{L}}[{WORD}]*{position}))\1(?![{WORD}])"#)),
        spaced: regex(format!(
            r#"{start}(?:[A-Za-z]:|~|\.{{1,2}})?[/\\](?:[^\s:"'`<>|]| (?=[\p{{L}}\p{{N}}(\[]))+?\.\p{{L}}[{WORD}]*(?=\.?(?:[\s:,;()\]]|$)){position}"#
        )),
        position: regex(r#"^(?:\(([0-9]+)(?:[,:] ?([0-9]+))?\)|["'`]?[,:]?(?: on)? line ([0-9]+)(?![0-9A-Za-z_]))"#.into()),
        url_position: regex(r":([0-9]+)(?::([0-9]+))?$".into()),
    }
});

fn all<'a>(pattern: &'a Regex, line: &'a str) -> impl Iterator<Item = Captures<'a>> {
    pattern.captures_iter(line).map_while(Result::ok)
}

/// The links on a line. They may overlap: the first that names a file is the link.
pub fn find(line: &str) -> Vec<Link> {
    let patterns = &*PATTERNS;
    let mut links = Vec::new();
    for found in patterns.url.find_iter(line).map_while(Result::ok) {
        links.push(Link { kind: Kind::Url, text: found.as_str().into(), start: found.start(), end: found.end() });
    }
    for found in patterns.file_url.find_iter(line).map_while(Result::ok) {
        let position = patterns.url_position.captures(found.as_str()).ok().flatten();
        let text = position.map_or_else(|| found.as_str().into(), |position| {
            let path = &found.as_str()[..position.get(0).map_or(0, |all| all.start())];
            match position.get(2) {
                Some(column) => format!("{path}#L{}C{}", &position[1], column.as_str()),
                None => format!("{path}#L{}", &position[1]),
            }
        });
        links.push(Link { kind: Kind::Path, text, start: found.start(), end: found.end() });
    }
    let urls: Vec<_> = links.iter().map(|link| link.start..link.end).collect();
    let mut add = |path: &str, start: usize| {
        let end = start + path.len();
        if urls.iter().any(|url| start < url.end && url.start < end) {
            return;
        }
        let has_position = path.rsplit_once(':').is_some_and(|(_, digits)| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()));
        let position = if has_position { None } else { patterns.position.captures(&line[end..]).ok().flatten() };
        let mut text = path.to_owned();
        if let Some(position) = position {
            for number in [position.get(1).or(position.get(3)), position.get(2)].into_iter().flatten() {
                text.push(':');
                text.push_str(number.as_str());
            }
        }
        links.push(Link { kind: Kind::Path, text, start, end });
    };
    for found in all(&patterns.quoted, line) {
        let Some(path) = found.get(2) else { continue };
        // The path pattern finds a quoted `dir/file` that has none of these.
        if path.as_str().contains([' ', ',', '\'']) || !path.as_str().contains(['/', '\\']) {
            add(path.as_str(), found.get(0).map_or(0, |all| all.start()) + 1);
        }
    }
    for found in patterns.spaced.find_iter(line).map_while(Result::ok).filter(|found| found.as_str().contains(' ')) {
        add(found.as_str(), found.start());
    }
    for found in all(&patterns.path, line) {
        let Some(path) = found.get(0) else { continue };
        add(path.as_str(), path.start());
        // It may be a tag instead, as in `[ERROR]src/a.ts`.
        if let Some(folder) = found.get(1) {
            add(&path.as_str()[folder.as_str().len()..], path.start() + folder.as_str().len());
        }
    }
    links
}

pub fn is_url(text: &str) -> bool {
    ["http://", "https://"].iter().any(|scheme| text.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme)))
}

/// A file on the environment's machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// The machine a terminal runs on, as far as paths need it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Host {
    pub name: String,
    pub home: String,
}

fn is_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes.get(2).is_none_or(|next| matches!(next, b'/' | b'\\'))
}

fn is_windows(path: &str) -> bool {
    is_drive(path) || path.starts_with("\\\\")
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || is_windows(path)
}

/// Any two leading separators name another machine to Windows, which would sign in there.
fn is_network(path: &str) -> bool {
    path.len() >= 2 && path.bytes().take(2).all(|byte| matches!(byte, b'/' | b'\\'))
}

fn join(base: &str, next: &str) -> String {
    if is_windows(base) {
        format!("{}\\{}", base.trim_end_matches(['/', '\\']), next.replace('/', "\\"))
    } else {
        format!("{}/{}", base.trim_end_matches('/'), next.trim_start_matches('/'))
    }
}

fn home_of(folder: &str) -> Option<String> {
    let mut parts = folder.split('/');
    match (parts.next()?, parts.next(), parts.next()) {
        ("", Some(root @ ("home" | "Users")), Some(user)) if !user.is_empty() => return Some(format!("/{root}/{user}")),
        ("", Some("root"), _) => return Some("/root".into()),
        _ => {}
    }
    let parts: Vec<_> = folder.splitn(4, ['/', '\\']).collect();
    let is_user = is_drive(folder) && parts.len() >= 3 && parts[1].eq_ignore_ascii_case("users") && !parts[2].is_empty();
    is_user.then(|| folder[..parts[0].len() + parts[1].len() + parts[2].len() + 2].into())
}

/// Splits `path:12:3` and `path:12-20`.
fn split_position(text: &str) -> (&str, Option<u32>, Option<u32>) {
    let tail = |text: &str| text.rsplit_once(':').filter(|(_, digits)| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())).map(|(path, digits)| (path.len(), digits.parse().unwrap_or(0)));
    let some = |number: u32| (number > 0).then_some(number);
    if let Some((path, last)) = text.rsplit_once('-')
        && !last.is_empty()
        && last.bytes().all(|byte| byte.is_ascii_digit())
        && let Some((end, line)) = tail(path)
    {
        return (&text[..end], some(line), None);
    }
    match tail(text) {
        None => (text, None, None),
        Some((end, last)) => match tail(&text[..end]) {
            Some((start, line)) => (&text[..start], some(line), some(last)),
            None => (&text[..end], some(last), None),
        },
    }
}

/// The file a link names, seen from the terminal's folder. None if its address cannot be read, or if
/// asking about it would reach another machine.
pub fn resolve(text: &str, folder: &str, host: &Host) -> Option<Target> {
    let target = if text.get(..7).is_some_and(|start| start.eq_ignore_ascii_case("file://")) {
        resolve_url(text, host)?
    } else {
        let (path, line, column) = split_position(text);
        let from_home = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\").filter(|_| is_windows(folder)));
        let path = if let Some(rest) = from_home {
            let home = Some(host.home.clone()).filter(|home| !home.is_empty()).or_else(|| home_of(folder));
            home.map_or_else(|| path.to_owned(), |home| join(&home, rest))
        } else if is_absolute(path) {
            path.to_owned()
        } else {
            let mut path = path;
            while let Some(rest) = path.strip_prefix("./") {
                path = rest;
            }
            join(folder, path)
        };
        Target { path, line, column }
    };
    (!is_network(&target.path)).then_some(target)
}

fn resolve_url(text: &str, host: &Host) -> Option<Target> {
    let url = url::Url::parse(text).ok()?;
    let name = url.host_str().unwrap_or_default();
    // Programs such as `ls` name the machine they ran on.
    if !(name.is_empty() || name.eq_ignore_ascii_case("localhost") || name.eq_ignore_ascii_case(&host.name)) {
        return None;
    }
    let mut path = decode(url.path());
    if path.starts_with('/') && is_drive(&path[1..]) {
        path.remove(0);
    }
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    let position = url.fragment().and_then(|hash| hash.strip_prefix(['L', 'l'])).unwrap_or_default();
    let (line, rest) = position.split_at(digits(position));
    let column = rest.strip_prefix(['C', 'c']).map(|rest| &rest[..digits(rest)]);
    let number = |text: &str| text.parse::<u32>().ok().filter(|number| *number > 0);
    Some(Target { path, line: number(line), column: column.and_then(number) })
}

/// Undoes percent escapes. A `%` that starts none stays as it is.
fn decode(path: &str) -> String {
    let mut out = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let [first, after @ ..] = rest {
        let escaped = after.get(..2).filter(|hex| *first == b'%' && hex.iter().all(u8::is_ascii_hexdigit)).and_then(|hex| std::str::from_utf8(hex).ok()).and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(escaped.unwrap_or(*first));
        rest = if escaped.is_some() { &after[2..] } else { after };
    }
    String::from_utf8(out).unwrap_or_else(|_| path.into())
}
