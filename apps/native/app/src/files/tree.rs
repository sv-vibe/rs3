//! What the file tree knows and which rows that makes. Follows `useDirectoryEntries.ts` and the
//! options `FileBrowserPanel.tsx` gives its tree. Paths use '/' and are below the folder; the
//! folder itself is "".
use std::{cmp::Ordering, collections::{BTreeMap, HashMap, HashSet}};

/// A folder that holds only itself through a link would open without end.
const OPENED_WITH_PARENT: usize = 16;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    pub is_folder: bool,
    pub is_ignored: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub path: String,
    /// The folders that hold nothing but the next one share its row.
    pub name: String,
    pub depth: usize,
    pub is_folder: bool,
    pub is_ignored: bool,
    pub is_expanded: bool,
}

#[derive(Default)]
pub struct Tree {
    listings: HashMap<String, Vec<Entry>>,
    pub expanded: HashSet<String>,
    /// Folders to open once they are listed: remembered ones, and those of a file to show.
    pub wanted: HashSet<String>,
    /// Folders just opened, and how many may open below them because they are alone there.
    opening: HashMap<String, usize>,
    /// Listed before something changed, so to be read again once they are on screen.
    stale: HashSet<String>,
    pub expands_all: bool,
}

pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

pub fn name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// Folders first, then by name with numbers in order.
fn order(a: &Entry, b: &Entry) -> Ordering {
    b.is_folder.cmp(&a.is_folder).then_with(|| natural(name(&a.path), name(&b.path))).then_with(|| a.path.cmp(&b.path))
}

/// Names with numbers in order.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
        let mut digits = String::new();
        while let Some(digit) = chars.next_if(char::is_ascii_digit) {
            digits.push(digit);
        }
        digits.trim_start_matches('0').to_owned()
    };
    loop {
        let order = match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (x, y) = (number(&mut a), number(&mut b));
                x.len().cmp(&y.len()).then(x.cmp(&y))
            }
            (Some(x), Some(y)) => {
                (a.next(), b.next());
                x.to_lowercase().cmp(y.to_lowercase())
            }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

impl Tree {
    pub fn is_listed(&self, folder: &str) -> bool {
        self.listings.contains_key(folder)
    }

    pub fn entry(&self, path: &str) -> Option<&Entry> {
        self.listings.get(parent(path))?.iter().find(|entry| entry.path == path)
    }

    /// Takes a folder's entries and returns the folders to list next.
    pub fn list(&mut self, folder: &str, mut entries: Vec<Entry>) -> Vec<String> {
        entries.retain(|entry| parent(&entry.path) == folder);
        entries.sort_by(order);
        self.stale.remove(folder);
        let folders: HashSet<&str> = entries.iter().filter(|entry| entry.is_folder).map(|entry| entry.path.as_str()).collect();
        let prefix = if folder.is_empty() { String::new() } else { format!("{folder}/") };
        let is_gone = |path: &str| {
            path.strip_prefix(&prefix).filter(|rest| !rest.is_empty()).is_some_and(|rest| {
                let child = &path[..prefix.len() + rest.find('/').unwrap_or(rest.len())];
                !folders.contains(child)
            })
        };
        self.listings.retain(|path, _| !is_gone(path));
        self.expanded.retain(|path| !is_gone(path));
        self.stale.retain(|path| !is_gone(path));

        let mut open: Vec<String> = entries.iter().filter(|entry| entry.is_folder && (self.wanted.remove(&entry.path) || self.expands_all && !entry.is_ignored)).map(|entry| entry.path.clone()).collect();
        let is_ignored = self.entry(folder).is_some_and(|entry| entry.is_ignored);
        if let Some(left) = self.opening.remove(folder)
            && left > 0
            && let [only] = entries.as_slice()
            && only.is_folder
            && (!only.is_ignored || is_ignored)
        {
            self.opening.insert(only.path.clone(), left - 1);
            open.push(only.path.clone());
        }
        self.listings.insert(folder.into(), entries);
        open.into_iter().filter(|path| self.expanded.insert(path.clone()) && !self.is_listed(path)).collect()
    }

    /// Opens or closes a folder. Returns whether it has to be listed.
    pub fn set_expanded(&mut self, folder: &str, expanded: bool) -> bool {
        if !expanded {
            self.expanded.remove(folder);
            self.expands_all = false;
            return false;
        }
        self.expanded.insert(folder.into());
        if self.is_listed(folder) {
            return false;
        }
        self.opening.insert(folder.into(), OPENED_WITH_PARENT);
        true
    }

    /// Opens every known folder but the ignored ones, which can hold tens of thousands of entries.
    pub fn expand_all(&mut self) -> Vec<String> {
        self.expands_all = true;
        let folders: Vec<String> = self.listings.values().flatten().filter(|entry| entry.is_folder && !entry.is_ignored).map(|entry| entry.path.clone()).collect();
        self.expanded.extend(folders.iter().cloned());
        folders.into_iter().filter(|path| !self.is_listed(path)).collect()
    }

    pub fn collapse_all(&mut self) {
        self.expands_all = false;
        self.expanded.clear();
        self.wanted.clear();
    }

    pub fn has_folders(&self) -> bool {
        self.listings.values().flatten().any(|entry| entry.is_folder)
    }

    pub fn is_all_expanded(&self) -> bool {
        let mut folders = self.listings.values().flatten().filter(|entry| entry.is_folder && !entry.is_ignored).peekable();
        folders.peek().is_some() && folders.all(|entry| self.expanded.contains(&entry.path))
    }

    /// Opens the folders above a path. Returns those to list.
    pub fn reveal(&mut self, path: &str) -> Vec<String> {
        let folders = path.match_indices('/').map(|(at, _)| &path[..at]);
        let mut list = Vec::new();
        for folder in folders {
            if self.entry(folder).is_none() {
                self.wanted.insert(folder.into());
            } else if self.expanded.insert(folder.into()) && !self.is_listed(folder) {
                list.push(folder.to_owned());
            }
        }
        list
    }

    pub fn mark_stale(&mut self) {
        self.stale.extend(self.listings.keys().cloned());
    }

    /// The outdated listings behind some rows, once each.
    pub fn take_stale<'a>(&mut self, rows: impl Iterator<Item = &'a Row>) -> Vec<String> {
        if self.stale.is_empty() {
            return vec![];
        }
        let mut found = Vec::new();
        for row in rows {
            let mut folder = if row.is_expanded { row.path.as_str() } else { parent(&row.path) };
            loop {
                if self.stale.remove(folder) {
                    found.push(folder.to_owned());
                }
                if folder.is_empty() {
                    break;
                }
                folder = parent(folder);
            }
        }
        found
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        self.add_rows("", 0, &mut rows);
        rows
    }

    fn add_rows(&self, folder: &str, depth: usize, rows: &mut Vec<Row>) {
        for entry in self.listings.get(folder).into_iter().flatten() {
            let (mut last, mut label) = (entry, name(&entry.path).to_owned());
            while last.is_folder
                && self.expanded.contains(&last.path)
                && let Some([only]) = self.listings.get(&last.path).map(Vec::as_slice)
                && only.is_folder
            {
                last = only;
                label = format!("{label}/{}", name(&only.path));
            }
            let is_expanded = last.is_folder && self.expanded.contains(&last.path);
            rows.push(Row { path: last.path.clone(), name: label, depth, is_folder: last.is_folder, is_ignored: last.is_ignored, is_expanded });
            if is_expanded {
                self.add_rows(&last.path, depth + 1, rows);
            }
        }
    }

    /// The rows of a search by name: what the server found, and what is listed here and fits.
    pub fn found(&self, query: &str, found: &[Entry]) -> Vec<Row> {
        let query = query.trim().to_lowercase();
        let mut entries: BTreeMap<String, Entry> = found.iter().map(|entry| (entry.path.clone(), entry.clone())).collect();
        for entry in self.listings.values().flatten().filter(|entry| entry.path.to_lowercase().contains(&query)) {
            entries.entry(entry.path.clone()).or_insert_with(|| entry.clone());
        }
        let above: Vec<String> = entries.keys().flat_map(|path| path.match_indices('/').map(|(at, _)| path[..at].to_owned())).collect();
        for path in above {
            let entry = self.entry(&path).cloned().unwrap_or(Entry { path: path.clone(), is_folder: true, is_ignored: false });
            entries.entry(path).or_insert(entry);
        }
        let mut tree = Tree { expanded: entries.values().filter(|entry| entry.is_folder).map(|entry| entry.path.clone()).collect(), ..Self::default() };
        for entry in entries.into_values() {
            tree.listings.entry(parent(&entry.path).into()).or_default().push(entry);
        }
        tree.listings.values_mut().for_each(|entries| entries.sort_by(order));
        tree.rows()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(paths: &[&str]) -> Vec<Entry> {
        paths.iter().map(|path| Entry { path: path.trim_end_matches('/').into(), is_folder: path.ends_with('/'), is_ignored: path.contains("node_modules") }).collect()
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|row| format!("{}{}", "  ".repeat(row.depth), row.name)).collect()
    }

    #[test]
    fn a_folder_opens_with_the_only_one_in_it() {
        let mut tree = Tree::default();
        assert!(tree.list("", entries(&["b10", "b9", "src/", "node_modules/"])).is_empty());
        assert_eq!(names(&tree.rows()), ["node_modules", "src", "b9", "b10"]);
        assert!(tree.set_expanded("src", true));
        assert_eq!(tree.list("src", entries(&["src/main/"])), ["src/main"]);
        assert_eq!(tree.list("src/main", entries(&["src/main/a", "src/main/b"])), Vec::<String>::new());
        assert_eq!(names(&tree.rows()), ["node_modules", "src/main", "  a", "  b", "b9", "b10"]);
        // Expand all leaves out what git ignores.
        assert_eq!(tree.expand_all(), Vec::<String>::new());
        assert!(!tree.expanded.contains("node_modules"));
    }

    #[test]
    fn what_a_folder_no_longer_holds_is_forgotten() {
        let mut tree = Tree::default();
        tree.list("", entries(&["a/", "b/"]));
        tree.set_expanded("a", true);
        tree.list("a", entries(&["a/x", "a/y"]));
        tree.mark_stale();
        let rows = tree.rows();
        let mut stale = tree.take_stale(rows.iter());
        stale.sort();
        assert_eq!(stale, ["", "a"]);
        tree.list("", entries(&["b/"]));
        assert_eq!(names(&tree.rows()), ["b"]);
        assert!(!tree.is_listed("a") && !tree.expanded.contains("a"));
    }

    #[test]
    fn a_file_deep_in_unlisted_folders_can_be_shown() {
        let mut tree = Tree::default();
        assert!(tree.reveal("a/b/c.rs").is_empty());
        assert_eq!(tree.list("", entries(&["a/", "z"])), ["a"]);
        assert_eq!(tree.list("a", entries(&["a/b/", "a/k"])), ["a/b"]);
        tree.list("a/b", entries(&["a/b/c.rs"]));
        assert_eq!(names(&tree.rows()), ["a", "  b", "    c.rs", "  k", "z"]);
        assert_eq!(names(&tree.found("c.r", &entries(&["q/w/c.rx"]))), ["a/b", "  c.rs", "q/w", "  c.rx"]);
    }
}
