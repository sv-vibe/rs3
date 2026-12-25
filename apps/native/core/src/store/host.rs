use std::{io, path::PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{SavedEnvironment, Store, files::JsonFile};
use crate::{host::electron::Found, net::{CredentialStore, Failure, Net, Paired, Route}};

/// How this app reaches an environment that has no lasting address of its own.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Via {
    /// The server this app starts.
    Local,
    /// The server this app starts in a WSL distribution; `None` is the default one.
    Wsl { distro: Option<String> },
    /// A tunnel this app opens.
    Ssh(SshTarget),
}

/// What `ssh` is asked for. Only what the user typed: the rest stays in the SSH configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SshTarget {
    pub alias: String,
    pub hostname: String,
    pub username: Option<String>,
    pub port: Option<u16>,
}

/// Choices about the servers this app runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HostSettings {
    pub local_environment: bool,
    /// Lets other machines reach the local server.
    pub network_access: bool,
    pub wsl: WslSettings,
    /// Names this install to servers it starts over SSH.
    pub launcher_id: String,
    #[serde(flatten)]
    other: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WslSettings {
    pub enabled: bool,
    pub distro: Option<String>,
    /// Runs no server on Windows itself.
    pub only: bool,
}

impl Default for HostSettings {
    fn default() -> Self {
        Self { local_environment: true, network_access: false, wsl: WslSettings::default(), launcher_id: String::new(), other: Map::new() }
    }
}

pub struct HostFile {
    file: JsonFile,
}

impl HostFile {
    pub(super) fn new(path: PathBuf) -> Self {
        Self { file: JsonFile::new(path) }
    }

    pub fn load(&self) -> io::Result<HostSettings> {
        Ok(self.file.read()?.value)
    }

    pub fn update(&self, change: impl FnOnce(&mut HostSettings)) -> io::Result<HostSettings> {
        self.file.update(|settings: &mut HostSettings| {
            change(settings);
            settings.clone()
        })
    }
}

impl Store {
    /// Pairs with an environment behind `via`, at the address it has now. Its older addresses are
    /// forgotten, because nothing says who listens there today.
    pub async fn pair_via(
        self: &std::sync::Arc<Self>,
        net: &Net,
        link: &str,
        label: &str,
        expected: Option<&str>,
        via: Via,
    ) -> Result<Paired, Failure> {
        let paired = net.pair(link, label, expected, std::sync::Arc::new(super::ForPairing(self.credentials.clone()))).await?;
        let (store, added) = (self.clone(), paired.clone());
        let saved = net.runtime().spawn_blocking(move || {
            store.cache.allow(&added.environment_id);
            store.connections.add_route(&added, Some(via))?;
            store.forget_unused_credentials()
        });
        let failed = |error: &dyn std::fmt::Display| Failure::Configuration(format!("The connection could not be saved: {error}"));
        saved.await.map_err(|error| failed(&error))?.map_err(|error| failed(&error))?;
        Ok(paired)
    }

    /// Moves an environment behind [`Via`] to the address it has now, keeping its sign-in.
    pub fn move_route(&self, environment: &str, address: &str) -> io::Result<Vec<Route>> {
        let known = self.connections.list()?.environments;
        let known = known.iter().find(|known| known.id == environment && known.via.is_some()).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let invalid = |failure: Failure| io::Error::new(io::ErrorKind::InvalidInput, format!("{failure:?}"));
        let mut routes = known.routes().map_err(invalid)?;
        let first = routes.first_mut().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        *first = Route::new(address, first.credential()).map_err(invalid)?;
        self.set_routes(environment, &routes)?;
        Ok(routes)
    }

    /// Adds environments another client on this machine knows, and returns the new ones. What is
    /// known here already stays as it is.
    pub fn take_over(&self, found: &Found) -> io::Result<Vec<SavedEnvironment>> {
        let known: Vec<_> = self.connections.list()?.environments.into_iter().map(|known| known.id).collect();
        for environment in found.environments.iter().filter(|environment| !known.contains(&environment.id)) {
            self.cache.allow(&environment.id);
            for (route, credential) in &environment.routes {
                if let Some(credential) = credential {
                    self.credentials.save(route.credential(), credential).map_err(io::Error::other)?;
                }
            }
            let routes: Vec<_> = environment.routes.iter().map(|(route, _)| route.clone()).collect();
            self.connections.take_over(&environment.id, &environment.label, &routes, environment.via.clone())?;
        }
        let new = self.connections.list()?.environments.into_iter().filter(|now| !known.contains(&now.id));
        Ok(new.collect())
    }
}
