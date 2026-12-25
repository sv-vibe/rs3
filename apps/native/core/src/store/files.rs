//! Small files that survive a crash and a second running instance.
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Serialize, de::DeserializeOwned};

/// Another instance holds the lock for one small write, so a longer wait means it hangs.
const LOCK_LIMIT: Duration = Duration::from_secs(5);

pub(super) struct Loaded<T> {
    pub value: T,
    /// Where a file that could not be understood was moved.
    pub set_aside: Option<PathBuf>,
}

/// A JSON document that is read whole and replaced whole.
pub(super) struct JsonFile {
    path: PathBuf,
}

impl JsonFile {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn read<T: DeserializeOwned + Default>(&self) -> io::Result<Loaded<T>> {
        match self.parse()? {
            Some(value) => Ok(Loaded { value, set_aside: None }),
            None => {
                let _lock = self.lock()?;
                self.read_locked()
            }
        }
    }

    /// Changes the document as it is on disk now, so what another instance wrote stays.
    pub fn update<T: DeserializeOwned + Serialize + Default, R>(
        &self,
        change: impl FnOnce(&mut T) -> R,
    ) -> io::Result<R> {
        let _lock = self.lock()?;
        let mut document = self.read_locked::<T>()?.value;
        let before = serde_json::to_vec_pretty(&document)?;
        let result = change(&mut document);
        let after = serde_json::to_vec_pretty(&document)?;
        if after != before {
            replace(&self.path, &self.beside("tmp"), &after, true)?;
        }
        Ok(result)
    }

    /// `None` means the file is damaged. A file that cannot be read at all is an error.
    fn parse<T: DeserializeOwned + Default>(&self) -> io::Result<Option<T>> {
        match fs::read(&self.path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Some(T::default())),
            Err(error) => Err(error),
        }
    }

    fn read_locked<T: DeserializeOwned + Default>(&self) -> io::Result<Loaded<T>> {
        if let Some(value) = self.parse()? {
            return Ok(Loaded { value, set_aside: None });
        }
        let mut stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        let mut kept = self.beside(&format!("damaged-{stamp}"));
        while kept.exists() {
            stamp += 1;
            kept = self.beside(&format!("damaged-{stamp}"));
        }
        fs::rename(&self.path, &kept)?;
        Ok(Loaded { value: T::default(), set_aside: Some(kept) })
    }

    fn lock(&self) -> io::Result<File> {
        create_private_dir(self.path.parent().unwrap_or(Path::new(".")))?;
        // A file of its own, because the document is replaced while the lock is held.
        let lock = OpenOptions::new().create(true).truncate(false).write(true).open(self.beside("lock"))?;
        let started = Instant::now();
        loop {
            match lock.try_lock() {
                Ok(()) => return Ok(lock),
                Err(TryLockError::WouldBlock) if started.elapsed() < LOCK_LIMIT => sleep(Duration::from_millis(2)),
                Err(TryLockError::WouldBlock) => {
                    return Err(io::Error::new(ErrorKind::TimedOut, "Another running copy of the app holds the file."));
                }
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
    }

    fn beside(&self, suffix: &str) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(".");
        name.push(suffix);
        name.into()
    }
}

/// Readers see the old content or the new, never a part. `durable` also covers a power loss.
pub(super) fn replace(path: &Path, temporary: &Path, bytes: &[u8], durable: bool) -> io::Result<()> {
    let written = write_new(temporary, bytes, durable).and_then(|()| rename(temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(temporary);
    }
    written?;
    #[cfg(unix)]
    if durable && let Some(directory) = path.parent() {
        File::open(directory)?.sync_all()?;
    }
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8], durable: bool) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    if durable { file.sync_all() } else { Ok(()) }
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempts = 0;
    loop {
        match fs::rename(from, to) {
            // A Windows virus scanner or indexer briefly holds files that were just written.
            Err(error) if cfg!(windows) && error.kind() == ErrorKind::PermissionDenied && attempts < 20 => {
                attempts += 1;
                sleep(Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

pub(super) fn create_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

pub(super) fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// A file name for an id a server chose, whatever characters it holds.
pub(super) fn name_for(id: &str) -> String {
    let hash = ring::digest::digest(&ring::digest::SHA256, id.as_bytes());
    hash.as_ref()[..16].iter().map(|byte| format!("{byte:02x}")).collect()
}
