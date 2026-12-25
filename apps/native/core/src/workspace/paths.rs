//! The folder paths of `packages/shared/src/path.ts`, `state/projects.ts` and `operations/projects.ts`.
//! They name folders of the server's machine, so both kinds of separator occur on every client.

pub fn is_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [letter, b':'] | [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
}

fn is_unc(path: &str) -> bool {
    path.starts_with("\\\\")
}

fn is_windows(path: &str) -> bool {
    is_drive(path) || is_unc(path)
}

pub fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || is_windows(path)
}

pub fn is_relative(path: &str) -> bool {
    path == "." || path == ".." || ["./", "../", ".\\", "..\\"].iter().any(|start| path.starts_with(start))
}

/// `normalizeProjectPathForDispatch`.
pub fn normalize(path: &str) -> String {
    let path = path.trim();
    let is_bare_drive = |path: &str| matches!(path.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic());
    if matches!(path, "" | "/" | "\\") || is_bare_drive(path) || path.len() == 3 && is_drive(path) {
        return path.into();
    }
    let trimmed = if path.starts_with('/') { path.trim_end_matches('/') } else { path.trim_end_matches(['/', '\\']) };
    match trimmed {
        "" => path.into(),
        drive if is_bare_drive(drive) => format!("{drive}\\"),
        trimmed => trimmed.into(),
    }
}

/// `normalizeProjectPathForComparison`.
pub fn comparable(path: &str) -> String {
    let path = normalize(path);
    if is_windows(&path) { path.replace('/', "\\").to_lowercase() } else { path }
}

/// `workspaceRelativeFilePath`: a path inside a folder, `.` for the folder itself.
pub fn relative_file(path: &str, root: &str) -> Option<String> {
    let strip = |path: &str| if matches!(path.as_bytes(), [b'/', rest @ ..] if rest.len() > 2 && is_drive(&path[1..])) { path[1..].to_owned() } else { path.to_owned() };
    let network = |path: &str| matches!(path.as_bytes(), [b'/' | b'\\', b'/' | b'\\', ..]);
    if root.is_empty() {
        return None;
    }
    let insensitive = is_windows(&strip(root)) || network(root) && is_unc(path);
    let plain = |path: &str| if insensitive { strip(&path.replace('\\', "/")) } else { path.to_owned() };
    let (path, root) = (plain(path), plain(root).trim_end_matches('/').to_owned());
    let fold = |path: &str| if insensitive { path.to_lowercase() } else { path.to_owned() };
    if fold(&path).trim_end_matches('/') == fold(&root) {
        return Some(".".into());
    }
    if !fold(&path).starts_with(&format!("{}/", fold(&root))) {
        return None;
    }
    let inside = path.get(root.len() + 1..)?.trim_start_matches('/').to_owned();
    let mut depth = 0;
    for part in inside.split('/') {
        match part {
            ".." => depth -= 1,
            "" | "." => {}
            _ => depth += 1,
        }
        if depth < 0 {
            return None;
        }
    }
    Some(inside)
}

fn separator(path: &str) -> char {
    match () {
        _ if is_windows(path) => '\\',
        _ if path.starts_with('/') => '/',
        _ if path.contains('\\') => '\\',
        _ => '/',
    }
}

fn ends_folder(path: &str) -> bool {
    path.ends_with('/') || !path.starts_with('/') && path.ends_with('\\')
}

fn last_separator(path: &str) -> Option<usize> {
    if path.starts_with('/') { path.rfind('/') } else { path.rfind(['/', '\\']) }
}

/// `ensureBrowseDirectoryPath`.
pub fn as_folder(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() || ends_folder(path) { path.into() } else { format!("{path}{}", separator(path)) }
}

/// `getBrowseDirectoryPath`: the folder whose entries are listed while `path` is typed.
pub fn folder_of(path: &str) -> &str {
    if ends_folder(path) {
        return path;
    }
    last_separator(path).map_or(path, |at| &path[..=at])
}

/// `getBrowseLeafPathSegment`: what is typed after the folder.
pub fn leaf(path: &str) -> &str {
    last_separator(path).map_or(path, |at| &path[at + 1..])
}

/// `appendBrowsePathSegment`.
pub fn enter(path: &str, folder: &str) -> String {
    format!("{}{folder}{}", folder_of(path), separator(path))
}

struct Absolute {
    root: String,
    separator: char,
    parts: Vec<String>,
}

fn parts(path: &str, separator: char) -> Vec<String> {
    path.split(|c| c == '/' || separator == '\\' && c == '\\').filter(|part| !part.is_empty()).map(str::to_owned).collect()
}

fn absolute(path: &str) -> Option<Absolute> {
    if is_drive(path) {
        return Some(Absolute { root: format!("{}\\", &path[..2]), separator: '\\', parts: parts(&path[2..], '\\') });
    }
    if is_unc(path) || path.starts_with("//") && !path.starts_with("///") {
        let separator = if is_unc(path) { '\\' } else { '/' };
        let mut parts = parts(path, separator);
        if parts.len() < 2 {
            return None;
        }
        let rest = parts.split_off(2);
        return Some(Absolute { root: format!("{separator}{separator}{}{separator}{}{separator}", parts[0], parts[1]), separator, parts: rest });
    }
    path.starts_with('/').then(|| Absolute { root: "/".into(), separator: '/', parts: parts(path, '/') })
}

/// `getBrowseParentPath`: the folder above, or none at a root.
pub fn parent(path: &str) -> Option<String> {
    let trimmed = normalize(path);
    if let Some(Absolute { root, separator, mut parts }) = absolute(&trimmed) {
        parts.pop()?;
        return Some(if parts.is_empty() { root } else { format!("{root}{}{separator}", parts.join(&separator.to_string())) });
    }
    let at = last_separator(&trimmed)?;
    Some(trimmed[..=at].into())
}

/// `resolveProjectPathForDispatch`: the folder to send, with `.` and `..` resolved.
pub fn dispatchable(path: &str, cwd: Option<&str>, windows: bool) -> String {
    let path = path.trim();
    let path = if windows || !path.starts_with("//") { path.to_owned() } else { format!("/{}", path.trim_start_matches('/')) };
    let from = cwd.filter(|cwd| !cwd.is_empty() && is_relative(&path));
    let base = match (from, path.strip_prefix("~/")) {
        (None, Some(rest)) => Some(Absolute { root: "~/".into(), separator: '/', parts: parts(rest, '/') }),
        _ => absolute(&normalize(from.unwrap_or(&path))),
    };
    let Some(mut base) = base else { return normalize(&path) };
    if from.is_some() {
        base.parts.extend(parts(&path, base.separator));
    } else if !base.parts.iter().any(|part| part == "." || part == "..") {
        return normalize(&path);
    }
    let mut kept: Vec<String> = vec![];
    for part in base.parts {
        match part.as_str() {
            "." => {}
            // The server knows what is above the home folder.
            ".." if base.root == "~/" && kept.last().is_none_or(|last| last == "..") => kept.push(part),
            ".." => drop(kept.pop()),
            _ => kept.push(part),
        }
    }
    normalize(&format!("{}{}", base.root, kept.join(&base.separator.to_string())))
}

/// `inferProjectTitleFromPath`.
pub fn title(path: &str) -> String {
    let path = normalize(path);
    let last = |parts: Vec<String>| parts.into_iter().next_back();
    let found = match absolute(&path) {
        Some(absolute) => last(absolute.parts).or_else(|| if absolute.separator == '/' || is_unc(&path) { last(parts(&absolute.root, absolute.separator)) } else { None }),
        None => last(parts(&path, '\\')),
    };
    found.unwrap_or(path)
}

/// `getAddProjectInitialQuery`: where browsing for a project starts.
pub fn initial_query(base: &str) -> String {
    let base = base.trim();
    if base.is_empty() {
        return "~/".into();
    }
    let anchored = base == "~" || is_absolute(base) || base.starts_with("~/") || is_relative(base);
    as_folder(&if anchored { base.to_owned() } else { format!("~/{base}") })
}

/// `getCloneDirectoryName`: the folder git would make for a remote.
pub fn clone_name(remote: &str) -> String {
    let remote = remote.trim();
    let is_local = !remote.contains("://") && (is_absolute(remote) || remote.starts_with("~/") || remote.starts_with("~\\") || is_relative(remote));
    let is_ssh = remote.starts_with("ssh://");
    let has_scheme = remote.contains("://");
    let remote = match () {
        _ if is_local => remote,
        _ if is_ssh || !has_scheme => remote.split('?').next().unwrap_or(""),
        _ => remote.split(['?', '#']).next().unwrap_or(""),
    };
    let scheme = remote.find("://");
    let is_file = remote.get(..8).is_some_and(|start| start.eq_ignore_ascii_case("file:///"));
    let has_login = !has_scheme && remote.split_once('@').is_some_and(|(user, rest)| !user.is_empty() && !user.contains(['/', '\\', ':']) && rest.split_once(':').is_some_and(|(host, _)| !host.is_empty() && !host.contains(['/', '\\'])));
    let has_host = scheme.is_some() && !is_file || has_login;
    let path = scheme.map_or(remote, |at| &remote[at + 3..]);
    let parts: Vec<&str> = path.split(['/', '\\', ':']).filter(|part| !part.trim().is_empty()).collect();
    let last = parts.last().map_or("", |last| last.trim());
    if has_host && (parts.len() < 2 || parts.len() == 2 && last.bytes().all(|b| b.is_ascii_digit())) {
        return String::new();
    }
    let name = last.strip_suffix(".git").unwrap_or(last);
    if matches!(name, "." | "..") { String::new() } else { name.into() }
}

/// `getCloneDestinationPath`.
pub fn clone_destination(folder: &str, name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        return folder.into();
    }
    let base = as_folder(folder);
    let name = if base.ends_with('\\') { name.replace('/', "\\") } else { name.to_owned() };
    format!("{base}{name}")
}

/// `relativeFolderPath` of `threadRepositories.ts`, with `..` where the target lies outside.
pub fn between(from: &str, to: &str) -> Option<String> {
    let split = |path: &str| -> Option<(String, Vec<String>)> {
        if path.starts_with('/') {
            return Some(("/".into(), parts(path, '/')));
        }
        let mut parts = parts(path, '\\');
        if path.starts_with('\\') {
            return Some(("\\".into(), parts));
        }
        let is_drive = parts.first().is_some_and(|drive| matches!(drive.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic()));
        is_drive.then(|| (parts.remove(0).to_lowercase(), parts))
    };
    let ((root, from), (other, to)) = (split(from)?, split(to)?);
    if root != other {
        return None;
    }
    let same = |a: &String, b: &String| if root == "/" { a == b } else { a.to_lowercase() == b.to_lowercase() };
    let shared = from.iter().zip(&to).take_while(|(a, b)| same(a, b)).count();
    let up = from[shared..].iter().map(|_| "..".to_owned());
    Some(up.chain(to[shared..].iter().cloned()).collect::<Vec<_>>().join("/"))
}
