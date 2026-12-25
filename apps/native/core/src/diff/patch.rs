//! Reads unified and Git patches the way `@pierre/diffs` does for the web app.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Change {
    #[default]
    Modified,
    /// Moved without another change.
    Renamed,
    RenamedAndModified,
    Added,
    Deleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Context,
    Removed,
    Added,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    pub text: String,
    /// The file ends here without a line break.
    pub unterminated: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hunk {
    /// A side without lines names the line before the change, as patches do.
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    /// The enclosing function or section Git names after `@@`.
    pub heading: String,
    pub lines: Vec<Line>,
}

impl Hunk {
    /// The numbers the first old and new line have, or would have.
    pub fn first(&self) -> (usize, usize) {
        (self.old_start + (self.old_count == 0) as usize, self.new_start + (self.new_count == 0) as usize)
    }

    /// The numbers just past the last old and new line.
    pub fn end(&self) -> (usize, usize) {
        let (old, new) = self.first();
        (old + self.old_count, new + self.new_count)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileDiff {
    pub path: String,
    pub previous_path: Option<String>,
    pub change: Change,
    pub mode: Option<String>,
    pub previous_mode: Option<String>,
    pub is_binary: bool,
    pub hunks: Vec<Hunk>,
}

/// The lines of the changed file, for the parts a patch leaves out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contents {
    pub new: Vec<String>,
}

impl FileDiff {
    pub fn counts(&self) -> (usize, usize) {
        let lines = || self.hunks.iter().flat_map(|hunk| &hunk.lines);
        (lines().filter(|line| line.kind == Kind::Added).count(), lines().filter(|line| line.kind == Kind::Removed).count())
    }

    /// The first old and new line number of the unchanged stretch before hunk `at`, and its length.
    /// The stretch after the last hunk is only known with the file's contents.
    pub fn gap(&self, at: usize, contents: Option<&Contents>) -> Option<(usize, usize, usize)> {
        let (old, new) = at.checked_sub(1).and_then(|before| self.hunks.get(before)).map_or((1, 1), Hunk::end);
        let length = match self.hunks.get(at) {
            Some(hunk) => hunk.first().1.saturating_sub(new).min(hunk.first().0.saturating_sub(old)),
            None => (contents?.new.len() + 1).saturating_sub(new),
        };
        (length > 0).then_some((old, new, length))
    }

    /// The file's lines, or none if they are not the ones this patch was made from.
    pub fn contents(&self, old: &str, new: &str) -> Option<Contents> {
        let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
        let same = |patch: &str, file: Option<&&str>| file.is_some_and(|file| *file == patch || bare(file) == bare(patch));
        let fits = |hunk: &Hunk| {
            let (mut old_at, mut new_at) = hunk.first();
            hunk.lines.iter().all(|line| {
                let fits = (line.kind == Kind::Added || same(&line.text, old.get(old_at - 1))) && (line.kind == Kind::Removed || same(&line.text, new.get(new_at - 1)));
                old_at += (line.kind != Kind::Added) as usize;
                new_at += (line.kind != Kind::Removed) as usize;
                fits
            })
        };
        let ends_alike = self.hunks.last().is_none_or(|hunk| {
            let (old_end, new_end) = hunk.end();
            (old.len() + 1).checked_sub(old_end) == (new.len() + 1).checked_sub(new_end)
        });
        (ends_alike && self.hunks.iter().all(fits)).then(|| Contents { new: new.into_iter().map(str::to_owned).collect() })
    }
}

/// What `git diff -w` compares.
pub(super) fn bare(text: &str) -> String {
    text.chars().filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n')).collect()
}

/// The files of a patch, in its order. Text that is no patch gives none.
pub fn parse(patch: &str) -> Vec<FileDiff> {
    let is_git = patch.lines().any(|line| line.starts_with("diff --git "));
    let lines: Vec<&str> = patch.split('\n').collect();
    let mut files: Vec<FileDiff> = Vec::new();
    // Lines the open hunk still owes, by its header.
    let mut owed: Option<(usize, usize)> = None;
    for (at, raw) in lines.iter().enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some((old, new)) = owed
            && let Some(file) = files.last_mut()
        {
            let is_body = matches!(line.as_bytes().first(), Some(b'+' | b'-' | b' ' | b'\\'));
            let due = old + new > 0;
            let ends = line.starts_with("diff --git ") || line.starts_with("@@ ") || !is_git && !due && opens_file(&lines, at);
            // Git's own version line ends a mailed patch.
            if !ends && (is_body && !(line == "-- " && !due) || line.is_empty() && due && at + 1 < lines.len()) {
                owed = Some(body_line(file, line, (old, new)));
                continue;
            }
            if !ends && !line.is_empty() || ends {
                owed = None;
            }
            if !ends {
                continue;
            }
        }
        if is_git && let Some(names) = line.strip_prefix("diff --git ") {
            files.push(from_git_header(names));
        } else if !is_git && opens_file(&lines, at) {
            files.push(FileDiff::default());
            header(files.last_mut().expect("just pushed"), line, false);
        } else if let Some(file) = files.last_mut() {
            match hunk_header(line) {
                Some(hunk) => {
                    owed = Some((hunk.old_count, hunk.new_count));
                    file.hunks.push(hunk);
                }
                None if file.hunks.is_empty() => header(file, line, is_git),
                None => {}
            }
        }
    }
    files.iter_mut().for_each(finish);
    files
}

fn opens_file(lines: &[&str], at: usize) -> bool {
    lines[at].starts_with("--- ") && lines.get(at + 1).is_some_and(|next| next.starts_with("+++ "))
}

fn body_line(file: &mut FileDiff, line: &str, (old, new): (usize, usize)) -> (usize, usize) {
    let Some(hunk) = file.hunks.last_mut() else { return (old, new) };
    let (kind, text) = match line.as_bytes().first() {
        Some(b'+') => (Kind::Added, &line[1..]),
        Some(b'-') => (Kind::Removed, &line[1..]),
        Some(b'\\') => {
            if let Some(last) = hunk.lines.last_mut() {
                last.unterminated = true;
            }
            return (old, new);
        }
        Some(_) => (Kind::Context, &line[1..]),
        None => (Kind::Context, ""),
    };
    hunk.lines.push(Line { kind, text: text.to_owned(), unterminated: false });
    (old.saturating_sub((kind != Kind::Added) as usize), new.saturating_sub((kind != Kind::Removed) as usize))
}

fn hunk_header(line: &str) -> Option<Hunk> {
    let (ranges, heading) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |text: &str| match text.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    };
    let ((old_start, old_count), (new_start, new_count)) = (range(old)?, range(new)?);
    Some(Hunk { old_start, old_count, new_start, new_count, heading: heading.trim().to_owned(), lines: vec![] })
}

fn from_git_header(names: &str) -> FileDiff {
    let mut file = FileDiff::default();
    // `a/<path> b/<path>` with the same path twice needs no guess about spaces in it.
    if let Some(path) = names.get(2..(names.len() - 1) / 2)
        && names == format!("a/{path} b/{path}")
    {
        file.path = path.to_owned();
        return file;
    }
    let (old, new) = if names.starts_with('"') {
        let end = quoted_end(names);
        (&names[..end], names[end..].trim_start())
    } else {
        let split = [" b/", " \"b/"].iter().filter_map(|mark| names.find(mark)).min().unwrap_or(names.len());
        (&names[..split], names[split..].trim_start())
    };
    let old = name(old, true);
    file.path = name(new, true);
    file.previous_path = (old != file.path).then_some(old);
    file
}

fn quoted_end(text: &str) -> usize {
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return at + 1,
            _ => {}
        }
    }
    text.len()
}

fn header(file: &mut FileDiff, line: &str, is_git: bool) {
    let rest = |prefix: &str| line.strip_prefix(prefix);
    if let Some(old) = rest("--- ") {
        let old = name(old.trim_start(), is_git);
        if old == "/dev/null" {
            file.change = Change::Added;
        } else {
            (file.path, file.previous_path) = (old.clone(), Some(old));
        }
    } else if let Some(new) = rest("+++ ") {
        let new = name(new.trim_start(), is_git);
        if new == "/dev/null" {
            file.change = Change::Deleted;
        } else {
            file.path = new;
        }
    } else if !is_git {
    } else if let Some(objects) = rest("index ") {
        file.mode = objects.split_once(' ').map(|(_, mode)| mode.trim().to_owned()).or(file.mode.take());
    } else if let Some(mode) = rest("new mode ") {
        file.mode = Some(mode.trim().to_owned());
    } else if let Some(mode) = rest("old mode ") {
        file.previous_mode = Some(mode.trim().to_owned());
    } else if let Some(mode) = rest("new file mode ") {
        (file.change, file.mode) = (Change::Added, Some(mode.trim().to_owned()));
    } else if let Some(mode) = rest("deleted file mode ") {
        (file.change, file.mode) = (Change::Deleted, Some(mode.trim().to_owned()));
    } else if let Some(likeness) = rest("similarity index ") {
        file.change = if likeness.starts_with("100%") { Change::Renamed } else { Change::RenamedAndModified };
    } else if let Some(old) = rest("rename from ").or_else(|| rest("copy from ")) {
        file.previous_path = Some(name(old, false));
    } else if let Some(new) = rest("rename to ").or_else(|| rest("copy to ")) {
        file.path = name(new, false);
    } else if line.starts_with("GIT binary patch") || line.starts_with("Binary files ") {
        file.is_binary = true;
    }
}

/// A file name as a header writes it: maybe quoted, maybe with a time after a tab.
fn name(raw: &str, strips_prefix: bool) -> String {
    let raw = raw.trim_end_matches(['\t', '\r', '\n']);
    let name = if raw.starts_with('"') { unquote(&raw[..quoted_end(raw)]) } else { raw.split('\t').next().unwrap_or(raw).to_owned() };
    match name.strip_prefix("a/").or_else(|| name.strip_prefix("b/")) {
        Some(path) if strips_prefix => path.to_owned(),
        _ => name,
    }
}

fn unquote(text: &str) -> String {
    let mut bytes = text.trim_matches('"').bytes().peekable();
    let mut out = Vec::new();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        match bytes.next() {
            Some(first @ b'0'..=b'7') => {
                let mut code = (first - b'0') as u32;
                for _ in 0..2 {
                    if let Some(next) = bytes.next_if(|byte| (b'0'..=b'7').contains(byte)) {
                        code = code * 8 + (next - b'0') as u32;
                    }
                }
                out.push(code as u8);
            }
            Some(b'n') => out.push(b'\n'),
            Some(b't') => out.push(b'\t'),
            Some(b'r') => out.push(b'\r'),
            Some(b'a') => out.push(7),
            Some(b'b') => out.push(8),
            Some(b'v') => out.push(11),
            Some(b'f') => out.push(12),
            Some(other) => out.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn finish(file: &mut FileDiff) {
    for hunk in &mut file.hunks {
        let count = |other: Kind| hunk.lines.iter().filter(|line| line.kind != other).count();
        let (old, new) = (count(Kind::Added), count(Kind::Removed));
        // A cut patch owes lines; the header must not claim them.
        let start = |start: usize, was: usize, is: usize| start + (was == 0 && is > 0) as usize - (was > 0 && is == 0 && start > 0) as usize;
        (hunk.old_start, hunk.new_start) = (start(hunk.old_start, hunk.old_count, old), start(hunk.new_start, hunk.new_count, new));
        (hunk.old_count, hunk.new_count) = (old, new);
    }
    let moved = file.previous_path.as_ref().is_some_and(|previous| *previous != file.path);
    if moved && file.change == Change::Modified {
        // `a/` and `b/` name the two sides, not folders.
        let previous = file.previous_path.as_deref().unwrap_or_default();
        if let (Some(old), Some(new)) = (previous.strip_prefix("a/"), file.path.strip_prefix("b/")) {
            let old = old.to_owned();
            file.path = new.to_owned();
            file.previous_path = Some(old);
        }
        if file.previous_path.as_ref() != Some(&file.path) {
            file.change = if file.hunks.is_empty() && !file.is_binary { Change::Renamed } else { Change::RenamedAndModified };
        }
    }
    if !matches!(file.change, Change::Renamed | Change::RenamedAndModified) {
        file.previous_path = None;
    }
}
