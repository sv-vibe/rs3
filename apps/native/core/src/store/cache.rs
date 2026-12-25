use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime},
};

use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};

use super::files::{create_private_dir, name_for, remove_if_present, replace};

/// A thread followed live keeps every item it streams and can grow without bound. Opening a larger
/// one again loads its recent window from the server instead.
const MAX_THREAD_BYTES: usize = 4 * 1024 * 1024;
const MAX_THREADS: usize = 256;
/// As stored, so compressed.
const MAX_ENVIRONMENT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A write that takes longer was cut off by a crash.
const ABANDONED_AFTER: Duration = Duration::from_secs(60 * 60);

/// Where a saved state ends in the server's event log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cursor {
    pub sequence: i64,
    /// Sequences of different logs cannot be compared.
    pub event_log: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub cursor: Cursor,
    /// The state as the caller encoded it.
    pub body: Vec<u8>,
}

/// The first line of a file, before the body. Both are in one compressed stream, whose checksum
/// covers them together.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Header {
    environment: String,
    /// `None` for the shell.
    thread: Option<String>,
    format: u32,
    cursor: Cursor,
}

/// The last shell and the recently opened threads of each environment, to show before the server
/// answers. `format` is the caller's version of its encoding; other versions read as absent.
///
/// Calls block on the disk, so make them off the UI thread. Losing any of it is harmless.
pub struct Cache {
    directory: PathBuf,
    /// Environments removed while the app runs. A save still under way must not bring one back.
    removed: Mutex<HashSet<String>>,
}

impl Cache {
    pub(super) fn new(directory: PathBuf) -> Self {
        Self { directory, removed: Mutex::default() }
    }

    pub fn load_shell(&self, environment: &str, format: u32) -> Option<Saved> {
        self.load(environment, None, format)
    }

    pub fn save_shell(&self, environment: &str, format: u32, cursor: &Cursor, body: &[u8]) -> io::Result<()> {
        self.save(environment, None, format, cursor, body)
    }

    pub fn load_thread(&self, environment: &str, thread: &str, format: u32) -> Option<Saved> {
        self.load(environment, Some(thread), format)
    }

    /// Keeps a stored copy that is further along in the same log. A thread too large to keep
    /// loses its older copy too, which would be out of date.
    pub fn save_thread(
        &self,
        environment: &str,
        thread: &str,
        format: u32,
        cursor: &Cursor,
        body: &[u8],
    ) -> io::Result<()> {
        if body.len() > MAX_THREAD_BYTES {
            return self.remove_thread(environment, thread);
        }
        self.save(environment, Some(thread), format, cursor, body)?;
        prune(&self.threads(environment))
    }

    pub fn remove_thread(&self, environment: &str, thread: &str) -> io::Result<()> {
        remove_if_present(&self.path(environment, Some(thread)))
    }

    /// Removes everything of an environment and refuses saves for it until [`Cache::allow`].
    pub(super) fn remove(&self, environment: &str) -> io::Result<()> {
        let mut removed = self.removed.lock().unwrap();
        removed.insert(environment.into());
        remove_directory(&self.environment(environment))
    }

    pub(super) fn allow(&self, environment: &str) {
        self.removed.lock().unwrap().remove(environment);
    }

    /// Removes what belongs to no known environment, such as what another instance saved for one
    /// that was being removed.
    pub(super) fn keep_only<'a>(&self, environments: impl Iterator<Item = &'a str>) -> io::Result<()> {
        let known: HashSet<_> = environments.map(name_for).collect();
        for entry in entries(&self.directory)? {
            if !known.contains(&*entry.file_name().to_string_lossy()) {
                remove_directory(&entry.path())?;
            }
        }
        Ok(())
    }

    fn load(&self, environment: &str, thread: Option<&str>, format: u32) -> Option<Saved> {
        let path = self.path(environment, thread);
        let mut stored = GzDecoder::new(File::open(&path).ok()?);
        let read = (|| {
            let header = read_header(&mut stored)?;
            let mut body = Vec::new();
            stored.read_to_end(&mut body)?;
            io::Result::Ok((header, body))
        })();
        let ours = |header: &Header| header.environment == environment && header.thread.as_deref() == thread;
        match read {
            Ok((header, body)) if ours(&header) && header.format == format => {
                // Pruning goes by when a thread was last used.
                let _ = File::options().append(true).open(&path).and_then(|file| file.set_modified(SystemTime::now()));
                Some(Saved { cursor: header.cursor, body })
            }
            Ok(_) => None,
            Err(_) => {
                let _ = remove_if_present(&path);
                None
            }
        }
    }

    fn save(
        &self,
        environment: &str,
        thread: Option<&str>,
        format: u32,
        cursor: &Cursor,
        body: &[u8],
    ) -> io::Result<()> {
        let header = Header {
            environment: environment.into(),
            thread: thread.map(str::to_owned),
            format,
            cursor: cursor.clone(),
        };
        let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
        serde_json::to_writer(&mut packed, &header)?;
        packed.write_all(b"\n")?;
        packed.write_all(body)?;
        let packed = packed.finish()?;

        let path = self.path(environment, thread);
        let removed = self.removed.lock().unwrap();
        if removed.contains(environment) {
            return Ok(());
        }
        if let Ok(file) = File::open(&path)
            && let Ok(stored) = read_header(&mut GzDecoder::new(file))
            && stored.format == format
            && stored.cursor.event_log.is_some()
            && stored.cursor.event_log == cursor.event_log
            && stored.cursor.sequence > cursor.sequence
        {
            return Ok(());
        }
        let directory = path.parent().unwrap_or(&self.directory);
        create_private_dir(directory)?;
        let temporary = directory.join(format!("{}.tmp", uuid::Uuid::new_v4()));
        replace(&path, &temporary, &packed, false)
    }

    fn environment(&self, environment: &str) -> PathBuf {
        self.directory.join(name_for(environment))
    }

    fn threads(&self, environment: &str) -> PathBuf {
        self.environment(environment).join("threads")
    }

    pub(super) fn path(&self, environment: &str, thread: Option<&str>) -> PathBuf {
        match thread {
            Some(thread) => self.threads(environment).join(name_for(thread)),
            None => self.environment(environment).join("shell"),
        }
    }
}

fn read_header(stored: &mut impl Read) -> io::Result<Header> {
    let mut line = Vec::new();
    for byte in stored.by_ref().take(64 * 1024).bytes() {
        match byte? {
            b'\n' => return Ok(serde_json::from_slice(&line)?),
            byte => line.push(byte),
        }
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

fn prune(directory: &Path) -> io::Result<()> {
    let now = SystemTime::now();
    let mut files = Vec::new();
    for entry in entries(directory)? {
        // Another instance may remove files at the same time.
        let Ok(metadata) = entry.metadata() else { continue };
        let age = metadata.modified().ok().and_then(|used| now.duration_since(used).ok()).unwrap_or_default();
        files.push((age, metadata.len(), entry.path()));
    }
    files.sort();
    let (mut kept, mut bytes) = (0, 0);
    for (age, length, path) in files {
        if path.extension().is_some() {
            if age > ABANDONED_AFTER {
                remove_if_present(&path)?;
            }
            continue;
        }
        kept += 1;
        bytes += length;
        if kept > MAX_THREADS || bytes > MAX_ENVIRONMENT_BYTES || age > MAX_AGE {
            remove_if_present(&path)?;
        }
    }
    Ok(())
}

fn entries(directory: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        entries => entries?.collect(),
    }
}

fn remove_directory(directory: &Path) -> io::Result<()> {
    match fs::remove_dir_all(directory) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
