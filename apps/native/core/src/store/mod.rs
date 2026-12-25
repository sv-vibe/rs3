//! What this machine remembers: connections, credentials, offline copies and client preferences.
//!
//! [`Store::open`] returns at once and shows no prompt. Everything else may block on the disk or,
//! for a few seconds, on the system's keyring, so call it off the UI thread.
mod cache;
mod connections;
mod credentials;
mod drafts;
mod files;
mod host;
mod instance;
mod local;
mod preferences;
mod sidebar;
#[cfg(test)]
mod tests;
mod vault;

#[cfg(target_os = "linux")]
pub(crate) use vault::chromium_passwords;
#[cfg(windows)]
pub(crate) use vault::unprotect;

use std::{
    env, io,
    path::{Path, PathBuf},
    sync::Arc,
};

pub use cache::{Cache, Cursor, Saved};
pub use connections::{Connections, KnownEnvironments, SavedEnvironment, SavedRoute};
pub use credentials::{Credentials, Keeping};
pub use sidebar::SidebarPreferences;
pub use host::{HostFile, HostSettings, SshTarget, Via, WslSettings};
pub use drafts::{Draft, DraftMap, Drafts, Unconfirmed};
pub use instance::{Claim, Instance, claim};
pub use preferences::{FollowUp, NotificationMode, Preferences, PreferencesFile, ReducedMotion, SendShortcut, Theme, WindowBounds};
pub use local::Local;

use crate::net::{Credential, CredentialStore, Failure, Net, Paired, Route};

/// Only packages carry a version, so what a developer runs never touches their data.
const NAME: &str = if option_env!("RS3_VERSION").is_some() { "rs3-native" } else { "rs3-native-dev" };
/// Keeps everything in this directory instead, with keyring entries of its own.
const DIRECTORY_VARIABLE: &str = "RS3_NATIVE_DIR";

pub struct Store {
    pub credentials: Arc<Credentials>,
    pub connections: Connections,
    pub cache: Cache,
    pub preferences: PreferencesFile,
    pub host: HostFile,
    pub drafts: Drafts,
    /// Where the files above are, for what else belongs to this machine.
    pub directory: PathBuf,
    pub local: Local,
}

impl Store {
    pub fn open() -> io::Result<Self> {
        let missing = || io::Error::new(io::ErrorKind::NotFound, "This account has no application directory.");
        if let Some(directory) = env::var_os(DIRECTORY_VARIABLE).filter(|value| !value.is_empty()) {
            let directory = std::path::absolute(directory)?;
            refuse_product_data(&directory)?;
            let service = format!("{NAME} {}", directory.display());
            return Ok(Self::at(&directory, &directory, Credentials::open(&service, &directory)));
        }
        let settings = dirs::config_local_dir().ok_or_else(missing)?.join(NAME);
        let caches = dirs::cache_dir().ok_or_else(missing)?.join(NAME);
        refuse_product_data(&settings)?;
        refuse_product_data(&caches)?;
        Ok(Self::at(&settings, &caches, Credentials::open(NAME, &settings)))
    }

    fn at(settings: &Path, caches: &Path, credentials: Credentials) -> Self {
        Self {
            credentials: Arc::new(credentials),
            connections: Connections::new(settings.join("connections.json")),
            cache: Cache::new(caches.join("cache")),
            preferences: PreferencesFile::new(settings.join("preferences.json")),
            host: HostFile::new(settings.join("host.json")),
            drafts: Drafts::new(settings.join("drafts.json"), settings.join("attachments")),
            local: Local::new(settings.join("local.json")),
            directory: settings.into(),
        }
    }

    /// Pairs and remembers the environment. Works with a locked or missing keyring; the sign-in is
    /// then only as lasting as [`Credentials::keeping`] says.
    pub async fn pair(
        self: &Arc<Self>,
        net: &Net,
        link: &str,
        label: &str,
        expected: Option<&str>,
    ) -> Result<Paired, Failure> {
        let paired = net.pair(link, label, expected, Arc::new(ForPairing(self.credentials.clone()))).await?;
        let (store, added) = (self.clone(), paired.clone());
        let saved = net.runtime().spawn_blocking(move || {
            store.cache.allow(&added.environment_id);
            store.connections.add(&added)
        });
        let failed = |error: &dyn std::fmt::Display| {
            Failure::Configuration(format!("The connection could not be saved: {error}"))
        };
        saved.await.map_err(|error| failed(&error))?.map_err(|error| failed(&error))?;
        Ok(paired)
    }

    /// Replaces an environment's routes, which must not be empty, and forgets credentials that no
    /// route uses any more.
    pub fn set_routes(&self, environment: &str, routes: &[Route]) -> io::Result<()> {
        if routes.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "An environment needs a route."));
        }
        self.connections.set_routes(environment, routes)?;
        self.forget_unused_credentials()
    }

    /// Forgets an environment with its credentials and offline copies. Drop its connection first.
    /// A keyring that cannot be changed now is cleaned up by a later [`Store::tidy`].
    pub fn remove(&self, environment: &str) -> io::Result<()> {
        self.retire(environment)?;
        self.drafts.tidy(|id| id != environment)
    }

    /// The same address may acquire a new identity without the user removing the old one.
    pub(crate) fn retire(&self, environment: &str) -> io::Result<()> {
        self.connections.remove(environment)?;
        let cleared = self.cache.remove(environment);
        self.forget_unused_credentials()?;
        cleared
    }

    /// Finishes removals that a crash or a locked keyring interrupted. Call it once after the
    /// window is open.
    pub fn tidy(&self) -> io::Result<()> {
        let known = self.connections.list()?.environments;
        self.cache.keep_only(known.iter().map(|environment| environment.id.as_str()))?;
        // Only explicit removal may discard an environment’s drafts.
        self.drafts.tidy(|_| true)?;
        self.forget_unused_credentials()
    }

    fn forget_unused_credentials(&self) -> io::Result<()> {
        for id in self.connections.unused_credentials()? {
            if self.credentials.remove(&id).is_ok() {
                self.connections.forgot_credential(&id)?;
            }
        }
        Ok(())
    }
}

/// Pairing reads the old credential only to keep this device's key, so a keyring that cannot give
/// it must not stand in the way.
struct ForPairing(Arc<Credentials>);

impl CredentialStore for ForPairing {
    fn load(&self, id: &str) -> Result<Option<Credential>, String> {
        Ok(self.0.load(id).unwrap_or_default())
    }
    fn save(&self, id: &str, credential: &Credential) -> Result<(), String> {
        self.0.save(id, credential)
    }
    fn remove(&self, id: &str) -> Result<(), String> {
        self.0.remove(id)
    }
}

/// The released apps keep live databases there.
fn refuse_product_data(directory: &Path) -> io::Result<()> {
    let resolved = resolve(directory);
    let home = dirs::home_dir().unwrap_or_default();
    if [".rs3", ".t3"].iter().any(|product| resolved.starts_with(resolve(&home.join(product)))) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "This directory belongs to the released app."));
    }
    Ok(())
}

/// Follows links in the part of the path that exists.
fn resolve(path: &Path) -> PathBuf {
    match (path.canonicalize(), path.parent(), path.file_name()) {
        (Ok(resolved), ..) => resolved,
        (_, Some(parent), Some(name)) => resolve(parent).join(name),
        _ => path.into(),
    }
}

impl Store {
    pub fn file_draft(&self, key: &str) -> io::Result<Option<String>> {
        match std::fs::read_to_string(self.directory.join("file-drafts").join(files::name_for(key))) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn save_file_draft(&self, key: &str, text: Option<&str>) -> io::Result<()> {
        let path = self.directory.join("file-drafts").join(files::name_for(key));
        let Some(text) = text else { return files::remove_if_present(&path) };
        files::create_private_dir(&self.directory.join("file-drafts"))?;
        files::replace(&path, &path.with_extension(format!("{}.tmp", std::process::id())), text.as_bytes(), false)
    }
}
