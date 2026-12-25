use std::{
    collections::BTreeMap,
    fs, io,
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::files::{JsonFile, create_private_dir, remove_if_present, replace};

/// How long a copy may be on disk before a draft names it: it may just be being added.
const GRACE: Duration = Duration::from_secs(24 * 60 * 60);

/// What is written for a thread and not sent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<Value>,
    /// Markdown.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// What an entry holds is the app's business, but for `copy`: the name of a file made by
    /// [`Drafts::keep`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Value>,
    /// Messages on their way. No answer said yet whether they arrived.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sent: Vec<Unconfirmed>,
    /// The record of the response it replies to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<Value>,
    /// Set when it changes a queued message; the key then names that message as well.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit: Option<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Unconfirmed {
    /// The id it was sent with.
    pub message: String,
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Value>,
}

/// By `<environment>/<thread>`.
pub type DraftMap = BTreeMap<String, Draft>;

enum Write {
    Save(DraftMap),
    Forget(Vec<String>),
    Flush(mpsc::Sender<()>),
}

/// Unsent messages, and copies of files attached to them that exist nowhere else.
pub struct Drafts {
    shelf: Arc<Shelf>,
    writes: mpsc::Sender<Write>,
}

struct Shelf {
    index: JsonFile,
    folder: PathBuf,
}

impl Drafts {
    pub(super) fn new(index: PathBuf, folder: PathBuf) -> Self {
        let shelf = Arc::new(Shelf { index: JsonFile::new(index), folder });
        let (writes, queue) = mpsc::channel();
        let writer = shelf.clone();
        // One after another, so a copy goes only after the draft that named it was replaced.
        thread::spawn(move || queue.into_iter().for_each(|write| writer.write(write)));
        Self { shelf, writes }
    }

    pub fn load(&self) -> io::Result<DraftMap> {
        Ok(self.shelf.index.read()?.value)
    }

    /// Replaces all drafts, soon. [`Self::flush`] waits for it.
    pub fn save(&self, drafts: DraftMap) {
        let _ = self.writes.send(Write::Save(drafts));
    }

    /// Deletes copies, after the saves before it.
    pub fn forget(&self, copies: Vec<String>) {
        let _ = self.writes.send(Write::Forget(copies));
    }

    /// Returns once everything is on disk.
    pub fn flush(&self) {
        let (done, wait) = mpsc::channel();
        let _ = self.writes.send(Write::Flush(done));
        let _ = wait.recv_timeout(Duration::from_secs(5));
    }

    /// Stores a private copy and returns its name.
    pub fn keep(&self, bytes: &[u8]) -> io::Result<String> {
        let folder = &self.shelf.folder;
        create_private_dir(folder)?;
        let name = uuid::Uuid::new_v4().simple().to_string();
        replace(&folder.join(&name), &folder.join(format!("{name}.tmp")), bytes, true)?;
        Ok(name)
    }

    /// Where a copy is. None for a name that [`Self::keep`] cannot have given.
    pub fn path(&self, copy: &str) -> Option<PathBuf> {
        self.shelf.path(copy)
    }

    /// A path for a file that another app opens, in a folder of its own. It is deleted some days later.
    pub fn opened(&self, name: &str) -> io::Result<PathBuf> {
        let folder = self.shelf.folder.join("opened").join(uuid::Uuid::new_v4().simple().to_string());
        create_private_dir(&folder)?;
        Ok(folder.join(name))
    }

    /// Drops the drafts of environments that `is_known` denies, and copies that no draft names.
    pub(super) fn tidy(&self, is_known: impl Fn(&str) -> bool) -> io::Result<()> {
        self.shelf.tidy(is_known)
    }
}

impl Shelf {
    fn path(&self, copy: &str) -> Option<PathBuf> {
        uuid::Uuid::try_parse(copy).ok().filter(|id| id.simple().to_string() == copy).map(|_| self.folder.join(copy))
    }

    fn write(&self, write: Write) {
        match write {
            Write::Save(drafts) => {
                if let Err(error) = self.index.update(|held: &mut DraftMap| *held = drafts) {
                    eprintln!("unsent messages were not saved: {error}");
                }
            }
            Write::Forget(copies) => copies.iter().filter_map(|copy| self.path(copy)).for_each(|path| drop(remove_if_present(&path))),
            Write::Flush(done) => drop(done.send(())),
        }
    }

    fn tidy(&self, is_known: impl Fn(&str) -> bool) -> io::Result<()> {
        let named = |key: &str| is_known(key.split_once('/').map_or(key, |(environment, _)| environment));
        let read = || self.index.read::<DraftMap>().map(|loaded| loaded.value);
        if read()?.keys().any(|key| !named(key)) {
            self.index.update(|index: &mut DraftMap| index.retain(|key, _| named(key)))?;
        }
        let index = read()?;
        let files = index.values().flat_map(|draft| draft.files.iter().chain(draft.sent.iter().flat_map(|sent| &sent.files)));
        let used: Vec<&str> = files.filter_map(|entry| entry["copy"].as_str()).collect();
        let files = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            files => files?,
        };
        for folder in fs::read_dir(self.folder.join("opened")).into_iter().flatten().flatten() {
            if folder.metadata()?.modified()?.elapsed().is_ok_and(|age| age > GRACE) {
                // A file that is still open on Windows waits for the next time.
                let _ = fs::remove_dir_all(folder.path());
            }
        }
        for file in files.flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            let is_copy = self.path(name.trim_end_matches(".tmp")).is_some();
            let age = file.metadata().and_then(|data| data.modified()).map(|at| SystemTime::now().duration_since(at).unwrap_or_default());
            if is_copy && !used.contains(&&*name) && age.is_ok_and(|age| age > GRACE) {
                remove_if_present(&file.path())?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::Folder, *};
    use serde_json::json;

    #[test]
    fn tidying_keeps_what_a_draft_names_and_what_is_new() {
        let folder = Folder::new();
        let drafts = Drafts::new(folder.0.join("drafts.json"), folder.0.join("attachments"));
        let copies = ["used", "sent", "abandoned", "of a removed environment"].map(|text| drafts.keep(text.as_bytes()).unwrap());
        let fresh = drafts.keep(b"just added").unwrap();
        for copy in &copies {
            let file = fs::File::options().write(true).open(drafts.path(copy).unwrap()).unwrap();
            file.set_modified(SystemTime::now() - 2 * GRACE).unwrap();
        }
        let of = |copy: &str| vec![json!({"copy": copy})];
        let sent = vec![Unconfirmed { message: "m".into(), text: "words".into(), files: of(&copies[1]) }];
        let map = [("home/a", Draft { files: of(&copies[0]), sent, ..Default::default() }), ("gone/b", Draft { files: of(&copies[3]), ..Default::default() })];
        drafts.save(map.map(|(key, draft)| (key.to_owned(), draft)).into());
        drafts.flush();
        drafts.tidy(|environment| environment == "home").unwrap();
        let left = |copy: &str| drafts.path(copy).unwrap().exists();
        assert_eq!([left(&copies[0]), left(&copies[1]), left(&copies[2]), left(&copies[3]), left(&fresh)], [true, true, false, false, true]);
        assert_eq!(drafts.load().unwrap().into_keys().collect::<Vec<_>>(), ["home/a"]);
        assert_eq!(drafts.path("../connections.json"), None);
    }
}
