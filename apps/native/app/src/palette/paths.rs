//! Folders as they are typed and browsed, and where a clone goes. Ports `state/projects.ts`,
//! `state/filesystem.ts` and `operations/projects.ts` of `packages/client-runtime`; `paths.json`
//! holds what those answer to generated input.
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

/// A Git host projects can be cloned from.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub kind: String,
    pub label: String,
    /// How its repositories are written.
    pub hint: String,
    pub public_host: Option<String>,
    pub clones_over_https: bool,
    /// Offered until the user says otherwise.
    pub is_default: bool,
}

pub static HOSTS: LazyLock<Vec<Host>> = LazyLock::new(|| serde_json::from_str(include_str!("hosts.json")).expect("the bundled hosts are JSON"));

/// Latin letters without their accents, others as they are.
fn plain_latin(text: &str) -> String {
    let mut plain = String::new();
    for c in ComposingNormalizerBorrowed::new_nfc().normalize(text).chars() {
        let known = match c {
            _ if c.is_ascii() => "",
            'Ŀ' | 'Ł' => "L",
            'ŀ' | 'ł' => "l",
            'ŉ' | 'ŋ' => "n",
            'Ŋ' => "N",
            'Đ' | 'Ð' => "D",
            'đ' | 'ð' => "d",
            'ß' => "ss",
            'ẞ' => "SS",
            'Ø' => "O",
            'ø' => "o",
            'Æ' => "AE",
            'æ' => "ae",
            'Œ' => "OE",
            'œ' => "oe",
            'Þ' => "TH",
            'þ' => "th",
            'Ħ' => "H",
            'ħ' => "h",
            'ı' => "i",
            'ĸ' => "q",
            'Ŧ' => "T",
            'ŧ' => "t",
            _ => "",
        };
        if !known.is_empty() {
            plain.push_str(known);
            continue;
        }
        let parts: Vec<char> = DecomposingNormalizerBorrowed::new_nfkd().normalize(c.encode_utf8(&mut [0; 4])).chars().collect();
        if parts[0].is_ascii_alphabetic() { plain.extend(parts.into_iter().filter(|c| !matches!(c, '\u{300}'..='\u{36f}'))) } else { plain.push(c) }
    }
    plain
}

fn fold_text(text: &str) -> String {
    plain_latin(&text.to_lowercase()).replace('ς', "σ")
}

fn is_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [letter, b':'] | [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
}

fn is_unc(path: &str) -> bool {
    path.starts_with("\\\\")
}

pub fn is_windows_path(path: &str) -> bool {
    is_unc(path) || is_drive(path)
}

pub fn is_relative(path: &str) -> bool {
    path == "." || path == ".." || ["./", "../", ".\\", "..\\"].iter().any(|start| path.starts_with(start))
}

fn separator(path: &str) -> char {
    match path {
        _ if is_windows_path(path) => '\\',
        _ if path.starts_with('/') => '/',
        _ if path.contains('\\') => '\\',
        _ => '/',
    }
}

pub fn ends_in_separator(path: &str) -> bool {
    path.ends_with('/') || !path.starts_with('/') && path.ends_with('\\')
}

fn segments(path: &str, separator: char) -> Vec<&str> {
    path.split(|c| c == '/' || separator == '\\' && c == '\\').filter(|part| !part.is_empty()).collect()
}

fn last_separator(path: &str) -> Option<usize> {
    if path.starts_with('/') { path.rfind('/') } else { path.rfind(['/', '\\']) }
}

/// The root of an absolute path, its separator and the folders below it.
fn split(path: &str) -> Option<(String, char, Vec<&str>)> {
    if is_drive(path) {
        return Some((format!("{}\\", &path[..2]), '\\', segments(path.get(3..).unwrap_or(""), '\\')));
    }
    if is_unc(path) || path.starts_with("//") && !path.starts_with("///") {
        let mark = if is_unc(path) { '\\' } else { '/' };
        let parts = segments(path, mark);
        let [server, share, rest @ ..] = &parts[..] else { return None };
        return Some((format!("{mark}{mark}{server}{mark}{share}{mark}"), mark, rest.to_vec()));
    }
    path.starts_with('/').then(|| ("/".into(), '/', segments(path, '/')))
}

/// Without the separators at its end, except where they are all there is.
fn tidy(path: &str) -> String {
    let path = path.trim();
    let is_bare_drive = |path: &str| matches!(path.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic());
    let is_root = matches!(path, "" | "/" | "\\") || is_drive(path) && path.len() == 3 || is_bare_drive(path);
    let short = if path.starts_with('/') { path.trim_end_matches('/') } else { path.trim_end_matches(['/', '\\']) };
    match short {
        _ if is_root || short.is_empty() => path.into(),
        short if is_bare_drive(short) => format!("{short}\\"),
        short => short.into(),
    }
}

pub fn same_folder(left: &str, right: &str) -> bool {
    let key = |path: &str| {
        let path = tidy(path);
        if is_windows_path(&path) { path.replace('/', "\\").to_lowercase() } else { path }
    };
    key(left) == key(right)
}

/// Whether the text names a folder to browse rather than something to find.
pub fn is_path(text: &str, windows: bool) -> bool {
    ["./", "../", ".\\", "..\\", "/", "~/"].iter().any(|start| text.starts_with(start)) || windows && is_windows_path(text)
}

fn one_root(path: &str, windows: bool) -> String {
    if windows || !path.starts_with("//") { path.into() } else { format!("/{}", path.trim_start_matches('/')) }
}

/// The folder a typed path lists, and the start of a name in it.
pub fn browsed(text: &str, windows: bool) -> (String, String) {
    let text = if is_drive(text) && text.len() == 2 { format!("{text}\\") } else { one_root(text, windows) };
    let name = if ends_in_separator(&text) { "" } else { &text[last_separator(&text).map_or(0, |at| at + 1)..] };
    (folder(&text).into(), name.into())
}

fn folder(path: &str) -> &str {
    if ends_in_separator(path) { path } else { last_separator(path).map_or(path, |at| &path[..=at]) }
}

pub fn parent(path: &str) -> Option<String> {
    let short = tidy(path);
    if let Some((root, mark, parts)) = split(&short) {
        let (_, above) = parts.split_last()?;
        return Some(if above.is_empty() { root } else { format!("{root}{}{mark}", above.join(&mark.to_string())) });
    }
    last_separator(&short).map(|at| short[..=at].into())
}

pub fn below(path: &str, name: &str) -> String {
    format!("{}{name}{}", folder(path), separator(path))
}

fn as_folder(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() || ends_in_separator(path) { path.into() } else { format!("{path}{}", separator(path)) }
}

/// The path a server is given. `.` and `..` start from `cwd`; the server knows its own `~`.
pub fn resolve(text: &str, cwd: Option<&str>, windows: bool) -> String {
    let text = one_root(text.trim(), windows);
    let from = cwd.filter(|cwd| !cwd.is_empty() && is_relative(&text)).map(tidy);
    let short = tidy(&text);
    let (root, mark, mut parts) = match &from {
        None if text.starts_with("~/") => ("~/".to_owned(), '/', segments(&text[2..], '/')),
        None => match split(&short) {
            Some(parts) => parts,
            None => return short,
        },
        Some(from) => match split(from) {
            Some(parts) => parts,
            None => return short,
        },
    };
    if from.is_some() {
        parts.extend(segments(&text, mark));
    } else if !parts.iter().any(|part| matches!(*part, "." | "..")) {
        return short;
    }
    let mut kept: Vec<&str> = Vec::new();
    for part in parts {
        match part {
            "." => {}
            // The server resolves what is above the home folder.
            ".." if root == "~/" && kept.last().is_none_or(|last| *last == "..") => kept.push(part),
            ".." => drop(kept.pop()),
            part => kept.push(part),
        }
    }
    tidy(&format!("{root}{}", kept.join(&mark.to_string())))
}

/// What a project in this folder is called.
pub fn title(path: &str) -> String {
    let path = tidy(path);
    let parts = match split(&path) {
        Some((root, mark, parts)) if parts.is_empty() && (mark == '/' || is_unc(&path)) => segments(&root, mark).last().map(|last| last.to_string()),
        Some((.., parts)) => parts.last().map(|last| last.to_string()),
        None => path.split(['/', '\\']).rfind(|part| !part.is_empty()).map(str::to_owned),
    };
    parts.unwrap_or(path)
}

/// Where browsing starts, given the user's setting.
pub fn start(base: &str) -> String {
    let base = base.trim();
    let is_anchored = base == "~" || base.starts_with('/') || is_windows_path(base) || base.starts_with("~/") || is_relative(base);
    match base {
        "" => "~/".into(),
        _ if is_anchored => as_folder(base),
        _ => as_folder(&format!("~/{base}")),
    }
}

/// How well a folder's name fits, less being better.
fn fit(name: &str, typed: &str) -> Option<usize> {
    let (name_chars, typed_chars): (Vec<char>, Vec<char>) = (name.chars().collect(), typed.chars().collect());
    let extra = name_chars.len().saturating_sub(typed_chars.len()).min(64);
    if name == typed {
        return Some(0);
    }
    if name.starts_with(typed) {
        return Some(1000 + extra);
    }
    let places: Vec<usize> = name_chars.windows(typed_chars.len()).enumerate().filter(|(_, part)| *part == typed_chars).map(|(at, _)| at).collect();
    if let Some(at) = places.iter().find(|at| **at > 0 && " -_.".contains(name_chars[**at - 1])) {
        return Some(2000 + at * 2 + extra);
    }
    if let Some(at) = places.first() {
        return Some(3000 + at * 2 + extra);
    }
    let (mut from, mut first, mut last, mut gaps) = (0, None, None, 0);
    for c in &typed_chars {
        let at = from + name_chars[from..].iter().position(|other| other == c)?;
        first = first.or(Some(at));
        gaps += last.map_or(0, |last| at - last - 1);
        (last, from) = (Some(at), at + 1);
    }
    let (first, last) = (first?, last?);
    Some(4000 + first * 2 + gaps * 3 + (last - first + 1 - typed_chars.len()) + extra)
}

/// The folders whose names fit what is typed, best first, and the one it names in full.
pub fn matching<'a>(entries: &'a [(String, String)], typed: &str) -> (Vec<&'a (String, String)>, Option<&'a (String, String)>) {
    let shown = |entry: &&(String, String)| typed.starts_with('.') || !entry.0.starts_with('.');
    let candidates = entries.iter().filter(shown);
    if typed.is_empty() {
        return (candidates.collect(), None);
    }
    let (lower, folded) = (typed.to_lowercase(), fold_text(typed));
    let mut found: Vec<(usize, &(String, String))> = candidates
        .filter_map(|entry| {
            let fits = [fit(&entry.0.to_lowercase(), &lower), fit(&fold_text(&entry.0), &folded)];
            Some((fits.into_iter().flatten().min()?, entry))
        })
        .collect();
    found.sort_by_key(|(fit, _)| *fit);
    let found: Vec<_> = found.into_iter().map(|(_, entry)| entry).collect();
    let exact = named(&found, typed, |left, right| left == right);
    (found, exact)
}

fn named<'a>(entries: &[&'a (String, String)], typed: &str, same: impl Fn(&str, &str) -> bool) -> Option<&'a (String, String)> {
    let composed = |text: &str| ComposingNormalizerBorrowed::new_nfc().normalize(text).into_owned();
    let same_composed = || {
        let mut found = entries.iter().filter(|entry| same(&composed(&entry.0), &composed(typed)));
        found.next().filter(|_| found.next().is_none())
    };
    entries.iter().find(|entry| same(&entry.0, typed)).or_else(same_composed).copied()
}

/// The same while a destination ends in the clone's own folder, which need not exist.
pub fn matching_destination<'a>(entries: &'a [(String, String)], typed: &str, own: &str, windows: bool) -> (Vec<&'a (String, String)>, Option<&'a (String, String)>) {
    let same = |left: &str, right: &str| if windows { left.to_lowercase() == right.to_lowercase() } else { left == right };
    let (found, _) = matching(entries, if same(typed, own) { "" } else { typed });
    let all: Vec<_> = entries.iter().collect();
    (found, if typed.is_empty() { None } else { named(&all, typed, same) })
}

/// What Tab writes: a folder's whole name if only one fits, else as far as they agree.
pub fn complete(entries: &[&(String, String)], typed: &str) -> Option<(String, bool)> {
    let composed = |text: &str| ComposingNormalizerBorrowed::new_nfc().normalize(text).into_owned();
    let (typed, folded) = (composed(typed).to_lowercase(), fold_text(typed));
    let as_typed: Vec<&str> = entries.iter().map(|entry| entry.0.as_str()).filter(|name| composed(name).to_lowercase().starts_with(&typed)).collect();
    let fitting: Vec<&str> = if as_typed.is_empty() { entries.iter().map(|entry| entry.0.as_str()).filter(|name| fold_text(name).starts_with(&folded)).collect() } else { as_typed.clone() };
    let [first, rest @ ..] = &fitting[..] else { return None };
    if rest.is_empty() {
        return Some((first.to_string(), true));
    }
    // Spelled as on disk first; a name's accents may be written in two ways.
    [str::to_owned as fn(&str) -> String, composed].into_iter().find_map(|spell| {
        let first: Vec<char> = spell(first).chars().collect();
        let common = |name: &&str| first.iter().zip(spell(name).chars()).take_while(|(left, right)| left.to_lowercase().eq(right.to_lowercase())).count();
        let mut shared: String = first[..rest.iter().map(common).min()?].iter().collect();
        while first.get(shared.chars().count()).is_some_and(|next| matches!(next, '\u{300}'..='\u{36f}')) {
            shared.pop();
        }
        let is_longer = |from: &str, to: &str| to.chars().count() > from.chars().count() && to.starts_with(from);
        let extends = is_longer(&typed, &composed(&shared).to_lowercase()) || as_typed.is_empty() && shared.chars().count() > typed.chars().count() && is_longer(&folded, &fold_text(&shared));
        extends.then_some((shared, false))
    })
}

static SHORTHAND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9-]{0,38}/[A-Za-z0-9._-]+$").expect("constant"));

/// The clone URL of something pasted: `owner/name` on the usual host, or a page of a repository.
pub fn clone_url(text: &str) -> String {
    let text = text.trim();
    let host = HOSTS.iter().find(|host| host.is_default);
    if SHORTHAND.is_match(text)
        && let Some((public, https)) = host.and_then(|host| Some((host.public_host.as_ref()?, host.clones_over_https)))
    {
        let path = if text.ends_with(".git") { text.to_owned() } else { format!("{text}.git") };
        return if https { format!("https://{public}/{path}") } else { format!("git@{public}:{path}") };
    }
    // Every page inside a project sits below its first `/-/`.
    if let Ok(mut url) = url::Url::parse(text)
        && matches!(url.scheme(), "http" | "https")
        && let Some((repository, _)) = url.path().to_owned().split_once("/-/")
        && repository.trim_start_matches('/').contains('/')
        && !repository.starts_with("/groups/")
    {
        url.set_path(repository);
        url.set_query(None);
        url.set_fragment(None);
        return url.into();
    }
    text.to_owned()
}

/// The name of the folder a clone gets.
pub fn clone_name(url: &str) -> String {
    let url = url.trim();
    let is_local = !url.contains("://") && (url.starts_with('/') || is_windows_path(url) || url.starts_with("~/") || url.starts_with("~\\") || is_relative(url));
    let is_url = url.contains("://");
    let short = if is_local {
        url
    } else if url.starts_with("ssh://") || !is_url {
        url.split('?').next().unwrap_or(url)
    } else {
        url.split(['?', '#']).next().unwrap_or(url)
    };
    let path = short.split_once("://").map_or(short, |(_, path)| path);
    let has_host = is_url && !url.to_lowercase().starts_with("file:///") || !is_url && !is_local && path.split_once(':').is_some_and(|(host, _)| host.contains('@') && !host.contains('/'));
    let parts: Vec<&str> = path.split(['/', '\\', ':']).filter(|part| !part.trim().is_empty()).collect();
    let last = parts.last().map_or("", |last| last.trim());
    if has_host && (parts.len() < 2 || parts.len() == 2 && last.chars().all(|c| c.is_ascii_digit())) {
        return String::new();
    }
    match last.strip_suffix(".git").unwrap_or(last) {
        "." | ".." => String::new(),
        name => name.into(),
    }
}

fn is_device(name: &str) -> bool {
    let name = name.split('.').next().unwrap_or("").trim_end_matches(' ').to_lowercase();
    let numbered = name.strip_prefix("com").or(name.strip_prefix("lpt"));
    matches!(name.as_str(), "con" | "prn" | "aux" | "nul") || numbered.is_some_and(|number| matches!(number.as_bytes(), [b'0'..=b'9']))
}

/// `<host>/<owner>/<name>`, as ghq lays clones out.
pub fn clone_tree(url: &str) -> Option<String> {
    let url = url.trim();
    let (host, path) = match url.split_once("://") {
        Some(("ssh", rest)) => rest.split_once('/').map(|(host, path)| (host, path.split('?').next().unwrap_or(path)))?,
        Some(("http" | "https", rest)) => rest.split_once('/').map(|(host, path)| (host, path.split(['?', '#']).next().unwrap_or(path)))?,
        Some(_) => return None,
        None if is_drive(url) => return None,
        None => url.split_once(':').filter(|(host, _)| !host.contains('/')).map(|(host, path)| (host, path.split('?').next().unwrap_or(path)))?,
    };
    let host = host.rsplit('@').next()?.split(':').next()?;
    let mut parts: Vec<&str> = [host].into_iter().chain(path.split('/').filter(|part| !part.is_empty())).collect();
    let last = parts.last_mut()?;
    *last = last.strip_suffix(".git").unwrap_or(last);
    let is_safe = |part: &&str| !matches!(*part, "" | "." | "..") && !part.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) && !part.ends_with([' ', '.']) && !is_device(part);
    (parts.len() > 1 && parts.iter().all(is_safe)).then(|| parts.join("/"))
}

pub fn clone_folder(base: &str, name: &str) -> String {
    if name.is_empty() {
        return base.into();
    }
    let base = as_folder(base);
    let name = if base.ends_with('\\') { name.replace('/', "\\") } else { name.into() };
    format!("{base}{name}")
}

/// Going into a folder while the destination keeps the clone's own name at its end.
pub fn destination_in(at: &str, chosen: &str, own: &str, windows: bool) -> String {
    let next = below(at, chosen);
    let is_own = if windows { chosen.to_lowercase() == own.to_lowercase() } else { chosen == own };
    if is_own { next } else { clone_folder(&next, own) }
}

/// The folder a new project of this name gets.
pub fn slug(name: &str) -> String {
    let folded = plain_latin(name).to_lowercase();
    let mut slug = String::new();
    for c in folded.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(64);
    let slug = slug.trim_end_matches('-');
    match slug {
        "" => "project".into(),
        slug if is_device(slug) && !slug.ends_with('0') => format!("{slug}-project"),
        slug => slug.into(),
    }
}

static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:'((?:[^']|'\\'')+)'|"([a-zA-Z]:[^"]*|\\\\[^"]*)"|"((?:[^"\\]|\\.)+)")\s*$"#).expect("constant"));
static ESCAPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\\([\s'"\\()\[\]{}<>|&;$`!*?#~^=,])"#).expect("constant"));

/// What a folder field holds after a change. A whole path pasted into it replaces what is there,
/// and file managers copy paths quoted or escaped for a shell.
pub fn pasted(before: &str, after: &str) -> String {
    let is_whole = |path: &str| path.starts_with('/') || path.starts_with("~/") || is_windows_path(path);
    let is_typing = match after.strip_prefix(before) {
        Some(added) => added.chars().count() == 1,
        None => before.starts_with(after),
    };
    if is_typing {
        return after.into();
    }
    if let Some(found) = QUOTED.captures(after)
        && before.starts_with(after[..found.get(0).expect("the match").start()].trim_end())
    {
        let part = |at: usize| found.get(at).map(|part| part.as_str());
        let path = part(1).map(|path| path.replace(r"'\''", "'")).or_else(|| part(2).map(str::to_owned)).or_else(|| part(3).map(|path| path.replace("\\\"", "\"").replace("\\$", "$").replace("\\`", "`").replace(r"\\", r"\")));
        if let Some(path) = path.filter(|path| is_whole(path)) {
            return path;
        }
    }
    let path = if before.ends_with(['/', '\\']) { after.strip_prefix(before).unwrap_or(after) } else { after };
    match path {
        path if !is_whole(path) => after.into(),
        path if is_windows_path(path) => path.into(),
        path => ESCAPED.replace_all(path, "$1").into_owned(),
    }
}
