use std::{collections::HashSet, io, path::PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Via, files::{JsonFile, Loaded}};
use crate::net::{Failure, Paired, Route};

/// One environment this machine knows. The credentials themselves are elsewhere.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedEnvironment {
    pub id: String,
    pub label: String,
    /// When via is set, the first route belongs to it. Only later routes have lasting addresses.
    pub routes: Vec<SavedRoute>,
    /// The address that worked last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_route: Option<String>,
    /// Kept, but not connected to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_off: bool,
    /// Set for an environment this app starts or tunnels to, whose address is another one each time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Via>,
    /// Written by a newer version of the app.
    #[serde(flatten)]
    other: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedRoute {
    pub address: String,
    /// The id its credential is stored under.
    pub credential: String,
    #[serde(flatten)]
    other: Map<String, Value>,
}

impl SavedEnvironment {
    /// For `Net::connect`.
    pub fn routes(&self) -> Result<Vec<Route>, Failure> {
        self.routes.iter().map(|route| Route::new(&route.address, &route.credential)).collect()
    }
}

impl From<&Route> for SavedRoute {
    fn from(route: &Route) -> Self {
        Self { address: route.address().into(), credential: route.credential().into(), other: Map::new() }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    environments: Vec<SavedEnvironment>,
    /// Credentials no route uses any more that the system's store may still hold.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unused_credentials: Vec<String>,
    #[serde(flatten)]
    other: Map<String, Value>,
}

impl Document {
    fn credentials(&self) -> HashSet<String> {
        self.environments.iter().flat_map(|environment| &environment.routes).map(|route| route.credential.clone()).collect()
    }
}

/// The known environments, in the user's order. Every call reads the file, which another running
/// instance may have changed, and may block for a moment.
pub struct Connections {
    file: JsonFile,
}

pub struct KnownEnvironments {
    pub environments: Vec<SavedEnvironment>,
    /// The file was damaged and has been moved here, so the list starts empty.
    pub set_aside: Option<PathBuf>,
}

impl Connections {
    pub(super) fn new(path: PathBuf) -> Self {
        Self { file: JsonFile::new(path) }
    }

    pub fn list(&self) -> io::Result<KnownEnvironments> {
        let Loaded { value, set_aside } = self.file.read::<Document>()?;
        Ok(KnownEnvironments { environments: value.environments, set_aside })
    }

    /// Adds a paired environment, or another route to a known one.
    pub(super) fn add(&self, paired: &Paired) -> io::Result<()> {
        self.add_route(paired, None)
    }

    pub(super) fn add_route(&self, paired: &Paired, via: Option<Via>) -> io::Result<()> {
        self.update(|document| {
            let route = SavedRoute::from(&paired.route);
            let known = document.environments.iter_mut().find(|known| known.id == paired.environment_id);
            match known {
                Some(known) if via.is_some() => {
                    known.is_off = false;
                    if known.via.is_some() && !known.routes.is_empty() {
                        known.routes.remove(0);
                    }
                    known.routes.retain(|saved| saved.address != route.address);
                    known.routes.insert(0, route);
                    known.via = via;
                    known.last_route.take_if(|last| !known.routes.iter().any(|route| route.address == *last));
                }
                Some(known) => {
                    known.is_off = false;
                    match known.routes.iter_mut().find(|known| known.address == route.address) {
                        Some(known) => known.credential = route.credential,
                        None => known.routes.push(route),
                    }
                }
                None => document.environments.push(SavedEnvironment {
                    id: paired.environment_id.clone(),
                    label: paired.label.clone(),
                    routes: vec![route],
                    last_route: None,
                    is_off: false,
                    via,
                    other: Map::new(),
                }),
            }
        })
    }

    pub(super) fn take_over(&self, id: &str, label: &str, routes: &[Route], via: Option<Via>) -> io::Result<()> {
        self.update(|document| {
            let routes = routes.iter().map(SavedRoute::from).collect();
            document.environments.push(SavedEnvironment { id: id.into(), label: label.into(), routes, last_route: None, is_off: false, via, other: Map::new() });
        })
    }

    pub fn rename(&self, id: &str, label: &str) -> io::Result<()> {
        self.change(id, |environment| environment.label = label.into())
    }

    pub fn set_off(&self, id: &str, is_off: bool) -> io::Result<()> {
        self.change(id, |environment| environment.is_off = is_off)
    }

    /// Cheap to call on every connection: it writes only when the address is another one.
    pub fn set_last_route(&self, id: &str, address: &str) -> io::Result<()> {
        self.change(id, |environment| environment.last_route = Some(address.into()))
    }

    /// Moves an environment to `index` in the list.
    pub fn move_to(&self, id: &str, index: usize) -> io::Result<()> {
        self.update(|document| {
            if let Some(from) = document.environments.iter().position(|environment| environment.id == id) {
                let environment = document.environments.remove(from);
                document.environments.insert(index.min(document.environments.len()), environment);
            }
        })
    }

    pub(super) fn set_routes(&self, id: &str, routes: &[Route]) -> io::Result<()> {
        self.change(id, |environment| {
            let known = std::mem::take(&mut environment.routes);
            environment.routes = routes
                .iter()
                .map(|route| {
                    let other = known.iter().find(|known| known.address == route.address());
                    SavedRoute { other: other.map(|known| known.other.clone()).unwrap_or_default(), ..route.into() }
                })
                .collect();
            environment.last_route.take_if(|last| !routes.iter().any(|route| route.address() == last));
        })
    }

    pub(super) fn remove(&self, id: &str) -> io::Result<()> {
        self.update(|document| document.environments.retain(|environment| environment.id != id))
    }

    pub(super) fn unused_credentials(&self) -> io::Result<Vec<String>> {
        Ok(self.file.read::<Document>()?.value.unused_credentials)
    }

    pub(super) fn forgot_credential(&self, id: &str) -> io::Result<()> {
        self.update(|document| document.unused_credentials.retain(|unused| unused != id))
    }

    fn change(&self, id: &str, change: impl FnOnce(&mut SavedEnvironment)) -> io::Result<()> {
        self.update(|document| {
            if let Some(environment) = document.environments.iter_mut().find(|environment| environment.id == id) {
                change(environment);
            }
        })
    }

    /// Notes in the same write which credentials lost their last route, so that a crash or a
    /// locked keyring cannot leave one behind for good.
    fn update(&self, change: impl FnOnce(&mut Document)) -> io::Result<()> {
        self.file.update(|document: &mut Document| {
            let before = document.credentials();
            change(document);
            let after = document.credentials();
            document.unused_credentials.extend(before.difference(&after).cloned());
            document.unused_credentials.retain(|unused| !after.contains(unused));
        })
    }
}
