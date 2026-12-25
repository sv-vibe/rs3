use std::{
    cell::Cell,
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::Duration,
};

use tokio::sync::watch;

use super::vault::{self, Vault, VaultError};
use crate::net::{Credential, CredentialStore};

/// A healthy keyring answers in milliseconds. One that shows a prompt goes on in the background.
const PATIENCE: Duration = Duration::from_secs(3);

/// Where sign-ins are kept. When this turns to `Saved` after another state, wake the environments
/// with `Wake::CredentialsChanged`.
#[derive(Clone, Debug, PartialEq)]
pub enum Keeping {
    /// Not known yet.
    Checking,
    /// In the operating system's store.
    Saved,
    /// The system's keyring is locked, or its prompt is open or was dismissed. Saved sign-ins wait
    /// for [`Credentials::unlock`]; new ones last until the app closes unless it is unlocked.
    Locked,
    /// The system's keyring does not answer. As with `Locked`, new sign-ins may be lost.
    NotAnswering,
    /// There is no usable keyring, for the given reason. Sign-ins last until the app closes.
    SessionOnly(String),
}

/// Sign-ins in the operating system's store. Whatever it cannot take now stays in memory and is
/// saved once it can, and never goes anywhere else. All calls to the store happen on one thread of
/// their own, so a store that hangs delays a caller by a few seconds at most.
pub struct Credentials {
    jobs: Sender<Job>,
    shared: Arc<Shared>,
    patience: Duration,
}

struct Shared {
    held: Mutex<Held>,
    keeping: watch::Sender<Keeping>,
}

struct Held {
    /// What the store does not have yet, by id. `None` is a removal.
    unsaved: HashMap<String, (u64, Option<Credential>)>,
    changes: u64,
    /// The last copies read, for a store that stops answering while the app runs.
    seen: HashMap<String, Credential>,
    /// False once the user dismissed a prompt, so that it does not come back by itself.
    may_ask: bool,
    /// The thread is inside the store, and whether a caller has given up waiting for that. Both
    /// change together with [`Keeping`], under this lock.
    busy: bool,
    stuck: bool,
}

type Answer = Result<Option<Credential>, VaultError>;

enum Job {
    /// Whether the store works, without showing a prompt.
    Probe,
    Load(String, Sender<Answer>),
    Flush(Sender<Answer>),
}

impl Credentials {
    pub(super) fn open(service: &str, directory: &Path) -> Self {
        Self::with_vault(vault::system(service, directory), PATIENCE)
    }

    pub(super) fn with_vault(vault: Box<dyn Vault>, patience: Duration) -> Self {
        let shared = Arc::new(Shared {
            held: Mutex::new(Held {
                unsaved: HashMap::new(),
                changes: 0,
                seen: HashMap::new(),
                may_ask: true,
                busy: false,
                stuck: false,
            }),
            keeping: watch::Sender::new(Keeping::Checking),
        });
        let (jobs, incoming) = channel();
        let worker = shared.clone();
        let started = std::thread::Builder::new().name("keyring".into()).spawn(move || worker.run(&*vault, incoming));
        if let Err(error) = started {
            shared.keeping.send_replace(Keeping::SessionOnly(error.to_string()));
        }
        let _ = jobs.send(Job::Probe);
        Self { jobs, shared, patience }
    }

    pub fn keeping(&self) -> watch::Receiver<Keeping> {
        self.shared.keeping.subscribe()
    }

    /// Shows the system's prompt again after it was dismissed. Returns at once; see [`Keeping`].
    pub fn unlock(&self) {
        self.shared.held.lock().unwrap().may_ask = true;
        let _ = self.jobs.send(Job::Load("unlock".into(), channel().0));
    }

    fn ask(&self, job: impl FnOnce(Sender<Answer>) -> Job) -> Answer {
        if self.shared.held.lock().unwrap().stuck {
            return Err(self.shared.late());
        }
        let (answer, answered) = channel();
        let _ = self.jobs.send(job(answer));
        match answered.recv_timeout(self.patience) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => Err(self.shared.late()),
            Err(RecvTimeoutError::Disconnected) => Err(VaultError::Missing("The keyring thread is gone.".into())),
        }
    }

    fn change(&self, id: &str, credential: Option<Credential>) {
        let mut held = self.shared.held.lock().unwrap();
        held.changes += 1;
        let change = (held.changes, credential);
        held.unsaved.insert(id.into(), change);
    }
}

impl CredentialStore for Credentials {
    fn load(&self, id: &str) -> Result<Option<Credential>, String> {
        if let Some((_, credential)) = self.shared.held.lock().unwrap().unsaved.get(id) {
            return Ok(credential.clone());
        }
        let error = match self.ask(|answer| Job::Load(id.into(), answer)) {
            Ok(found) => return Ok(found),
            Err(error) => error,
        };
        if let Some(seen) = self.shared.held.lock().unwrap().seen.get(id) {
            return Ok(Some(seen.clone()));
        }
        match error {
            VaultError::Missing(_) => Ok(None),
            VaultError::Locked => Err("The system keyring that holds the sign-in is locked.".into()),
            VaultError::Silent => Err("The system keyring that holds the sign-in does not answer.".into()),
            VaultError::Failed(why) => Err(format!("The system keyring refused to give the sign-in: {why}")),
        }
    }

    /// Succeeds even if the store cannot take it now: a pairing code or an old token is already
    /// spent. [`Credentials::keeping`] says whether it will last.
    fn save(&self, id: &str, credential: &Credential) -> Result<(), String> {
        self.change(id, Some(credential.clone()));
        let _ = self.ask(Job::Flush);
        Ok(())
    }

    /// Fails if the store may still hold it.
    fn remove(&self, id: &str) -> Result<(), String> {
        self.change(id, None);
        let _ = self.ask(Job::Flush);
        if self.shared.held.lock().unwrap().unsaved.contains_key(id) {
            return Err("The sign-in is still in the system keyring, which cannot be changed now.".into());
        }
        Ok(())
    }
}

impl Shared {
    fn run(&self, vault: &dyn Vault, jobs: Receiver<Job>) {
        for job in jobs {
            self.held.lock().unwrap().busy = true;
            let (answer, reply) = match job {
                Job::Probe => (Some(vault.load("probe", &|| false).map(|_| None)), None),
                Job::Load(id, reply) => (Some(self.load(vault, &id)), Some(reply)),
                Job::Flush(reply) => (None, Some(reply)),
            };
            let flushed = match &answer {
                Some(Err(error)) => Some(Err(error.clone())),
                _ => self.flush(vault).or(answer.as_ref().map(|_| Ok(()))),
            };
            let mut held = self.held.lock().unwrap();
            (held.busy, held.stuck) = (false, false);
            match flushed {
                None => {}
                Some(Ok(())) => self.show(Keeping::Saved),
                Some(Err(VaultError::Locked)) => self.show(Keeping::Locked),
                Some(Err(VaultError::Silent)) => self.show(Keeping::NotAnswering),
                Some(Err(VaultError::Missing(why) | VaultError::Failed(why))) => self.show(Keeping::SessionOnly(why)),
            }
            drop(held);
            if let Some(reply) = reply {
                let _ = reply.send(answer.unwrap_or(Ok(None)));
            }
        }
    }

    /// A caller stops waiting. A prompt also keeps the store busy, but then the reason is known.
    fn late(&self) -> VaultError {
        let mut held = self.held.lock().unwrap();
        held.stuck = held.busy;
        if *self.keeping.borrow() == Keeping::Locked {
            return VaultError::Locked;
        }
        if held.busy {
            self.show(Keeping::NotAnswering);
        }
        VaultError::Silent
    }

    fn load(&self, vault: &dyn Vault, id: &str) -> Answer {
        let secret = self.prompting(|ask| vault.load(id, ask))?;
        let credential: Option<Credential> = secret.and_then(|secret| serde_json::from_slice(&secret).ok());
        let mut held = self.held.lock().unwrap();
        match &credential {
            Some(credential) => held.seen.insert(id.into(), credential.clone()),
            None => held.seen.remove(id),
        };
        Ok(credential)
    }

    /// `None` means there was nothing to do.
    fn flush(&self, vault: &dyn Vault) -> Option<Result<(), VaultError>> {
        let next = || {
            let held = self.held.lock().unwrap();
            held.unsaved.iter().next().map(|(id, change)| (id.clone(), change.clone()))
        };
        let mut result = None;
        while let Some((id, (change, credential))) = next() {
            let saved = self.prompting(|ask| match &credential {
                Some(credential) => {
                    let secret = serde_json::to_vec(credential).map_err(|error| VaultError::Failed(error.to_string()))?;
                    vault.save(&id, &secret, ask)
                }
                None => vault.remove(&id, ask),
            });
            if saved.is_err() {
                return Some(saved);
            }
            let mut held = self.held.lock().unwrap();
            match credential {
                Some(credential) => held.seen.insert(id.clone(), credential),
                None => held.seen.remove(&id),
            };
            if held.unsaved.get(&id).is_some_and(|(latest, _)| *latest == change) {
                held.unsaved.remove(&id);
            }
            result = Some(saved);
        }
        result
    }

    fn prompting<T>(&self, work: impl FnOnce(&dyn Fn() -> bool) -> Result<T, VaultError>) -> Result<T, VaultError> {
        let asked = Cell::new(false);
        let result = work(&|| {
            asked.set(self.held.lock().unwrap().may_ask);
            if asked.get() {
                self.show(Keeping::Locked);
            }
            asked.get()
        });
        if asked.get() && matches!(result, Err(VaultError::Locked)) {
            self.held.lock().unwrap().may_ask = false;
        }
        result
    }

    fn show(&self, keeping: Keeping) {
        self.keeping.send_if_modified(|shown| {
            let changed = *shown != keeping;
            if changed {
                *shown = keeping;
            }
            changed
        });
    }
}
