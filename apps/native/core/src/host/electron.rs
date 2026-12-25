//! Reads what the Electron app saved, to take it over. Nothing there is ever changed, and its
//! server's data stays where it is.
use std::{fs, path::{Path, PathBuf}};

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::{net::{Credential, Route}, store::{HostSettings, SshTarget, Via, WindowBounds}};

/// Where the Electron app keeps things.
#[derive(Clone, Debug)]
pub struct Electron {
    /// `<rs3 home>/userdata`.
    state: PathBuf,
    /// Chromium's own folder, which holds a key on Windows.
    #[cfg_attr(not(windows), allow(dead_code))]
    profiles: Vec<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Found {
    pub environments: Vec<FoundEnvironment>,
    /// The client's settings under the names the web app uses.
    pub settings: Map<String, Value>,
    pub window: Option<WindowBounds>,
    pub window_maximized: bool,
    pub host: Option<FoundHost>,
}

#[derive(Debug, PartialEq)]
pub struct FoundHost {
    pub local_environment: bool,
    pub wsl_enabled: bool,
    pub wsl_distro: Option<String>,
    pub wsl_only: bool,
}

#[derive(Debug)]
pub struct FoundEnvironment {
    pub id: String,
    pub label: String,
    /// None if it is reached over SSH.
    pub routes: Vec<(Route, Option<Credential>)>,
    pub via: Option<Via>,
}

impl FoundHost {
    pub fn apply(&self, settings: &mut HostSettings) {
        settings.local_environment = self.local_environment;
        (settings.wsl.enabled, settings.wsl.distro, settings.wsl.only) = (self.wsl_enabled, self.wsl_distro.clone(), self.wsl_only);
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Catalog {
    targets: Vec<Value>,
    profiles: Vec<Value>,
    credentials: Vec<Value>,
}

impl Electron {
    pub fn find() -> Option<Self> {
        let configured = std::env::var_os("RS3_HOME").filter(|home| !home.is_empty()).map(PathBuf::from);
        let home = configured.or_else(|| Some(dirs::home_dir()?.join(".rs3")))?;
        let folder = dirs::config_dir()?;
        Self::at(&home, ["rs3-desktop", "rs3-desktop-nightly"].map(|name| folder.join(name)).to_vec())
    }

    /// `None` if the Electron app has saved nothing there.
    pub fn at(home: &Path, profiles: Vec<PathBuf>) -> Option<Self> {
        let state = home.join("userdata");
        let has_any = ["connection-catalog.json", "saved-environments.json", "client-settings.json", "desktop-settings.json"].iter().any(|name| state.join(name).is_file());
        has_any.then_some(Self { state, profiles })
    }

    /// May ask the user to unlock the keyring.
    pub fn read(&self) -> Found {
        let mut found = Found { settings: self.json("client-settings.json"), ..Default::default() };
        if let Some(settings) = found.settings.get_mut("settings").and_then(Value::as_object_mut).map(std::mem::take) {
            found.settings = settings;
        }
        self.read_desktop(&mut found);
        let keys = Keys::new(self);
        let catalog = self.json::<Map<String, Value>>("connection-catalog.json");
        let plain = catalog.get("encryptedCatalog").and_then(Value::as_str).and_then(|text| keys.open(text));
        if let Some(catalog) = plain.and_then(|text| serde_json::from_slice::<Catalog>(&text).ok()) {
            found.environments = from_catalog(&catalog);
        } else {
            // Connections of an older version, or those whose secrets cannot be read here.
            found.environments = self.from_registry(&keys);
        }
        found
    }

    fn json<T: for<'de> Deserialize<'de> + Default>(&self, name: &str) -> T {
        fs::read(self.state.join(name)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    fn read_desktop(&self, found: &mut Found) {
        let settings: Map<String, Value> = self.json("desktop-settings.json");
        if settings.is_empty() {
            return;
        }
        let bounds = settings.get("mainWindowBounds").cloned().and_then(|bounds| serde_json::from_value(bounds).ok());
        found.window = bounds.filter(|bounds: &WindowBounds| bounds.width >= 300. && bounds.height >= 300.);
        let flag = |name: &str| settings.get(name).and_then(Value::as_bool);
        found.window_maximized = flag("mainWindowMaximized").unwrap_or_default();
        found.host = Some(FoundHost {
            local_environment: flag("localEnvironmentEnabled").unwrap_or(true),
            wsl_enabled: flag("wslBackendEnabled").unwrap_or_else(|| settings.get("wslMode").is_some_and(|mode| mode == "wsl")),
            wsl_distro: settings.get("wslDistro").and_then(Value::as_str).map(Into::into),
            wsl_only: flag("wslOnly").unwrap_or_default(),
        });
    }

    fn from_registry(&self, keys: &Keys) -> Vec<FoundEnvironment> {
        let registry: Map<String, Value> = self.json("saved-environments.json");
        let records = registry.get("records").and_then(Value::as_array).into_iter().flatten();
        records
            .filter(|record| record.get("relayManaged").is_none())
            .filter_map(|record| {
                let (id, label) = (text(record, "environmentId")?, text(record, "label")?);
                let token = text(record, "encryptedBearerToken").and_then(|token| String::from_utf8(keys.open(&token)?).ok());
                Some(environment(id, label, record.get("desktopSsh"), text(record, "httpBaseUrl").as_deref(), |route| token.as_ref().map(|token| Credential::bearer(token, route.address()))))
            })
            .collect()
    }
}

fn text(value: &Value, name: &str) -> Option<String> {
    Some(value.get(name)?.as_str()?.to_owned())
}

fn environment(id: String, label: String, ssh: Option<&Value>, address: Option<&str>, credential: impl Fn(&Route) -> Option<Credential>) -> FoundEnvironment {
    let target = ssh.and_then(|target| serde_json::from_value::<SshTarget>(target.clone()).ok());
    // An address through a tunnel is of no use later.
    let route = address.filter(|_| target.is_none()).and_then(|address| Route::new(address, format!("{id}-{}", uuid::Uuid::new_v4())).ok());
    let routes = route.into_iter().map(|route| {
        let credential = credential(&route);
        (route, credential)
    });
    FoundEnvironment { id, label, routes: routes.collect(), via: target.map(Via::Ssh) }
}

fn from_catalog(catalog: &Catalog) -> Vec<FoundEnvironment> {
    let with = |entries: &[Value], id: &str| entries.iter().find(|entry| entry["connectionId"] == id).cloned();
    let mut found: Vec<FoundEnvironment> = Vec::new();
    for target in &catalog.targets {
        let (Some(id), Some(connection)) = (text(target, "environmentId"), text(target, "connectionId")) else { continue };
        let Some(profile) = with(&catalog.profiles, &connection) else { continue };
        if [profile.get("authorization"), profile.get("pairedOver")].contains(&Some(&"rs3-connect".into())) {
            continue;
        }
        // A learned address uses the sign-in of the one it was learned over.
        let signs_in = connection.strip_prefix("learned:").and_then(|rest| rest.split_once('@')).map_or(connection.as_str(), |(_, id)| id).to_owned();
        let paired_at = with(&catalog.profiles, &signs_in).and_then(|profile| text(&profile, "httpBaseUrl"));
        // The key behind the other kind of token never leaves the browser, so those pair again.
        let token = with(&catalog.credentials, &signs_in).map(|entry| entry["credential"].clone()).filter(|credential| credential["_tag"] == "BearerConnectionCredential").and_then(|credential| text(&credential, "token"));
        let label = text(target, "label").unwrap_or_else(|| id.clone());
        let next = environment(id, label, profile.get("target"), text(&profile, "httpBaseUrl").as_deref(), |_| Some(Credential::bearer(token.as_ref()?, paired_at.as_ref()?)));
        match found.iter_mut().find(|known| known.id == next.id) {
            Some(known) => {
                known.routes.extend(next.routes);
                known.via = known.via.take().or(next.via);
            }
            None => found.push(next),
        }
    }
    found
}

/// Opens what Electron's `safeStorage` has closed.
struct Keys {
    #[cfg(target_os = "linux")]
    keyring: std::cell::OnceCell<Vec<Vec<u8>>>,
    #[cfg(windows)]
    keys: Vec<Vec<u8>>,
}

#[cfg(target_os = "linux")]
impl Keys {
    fn new(_: &Electron) -> Self {
        Self { keyring: Default::default() }
    }

    fn open(&self, text: &str) -> Option<Vec<u8>> {
        let sealed = BASE64.decode(text).ok()?;
        if let Some(sealed) = sealed.strip_prefix(b"v10") {
            return open_cbc(b"peanuts", sealed);
        }
        let sealed = sealed.strip_prefix(b"v11")?;
        let passwords = self.keyring.get_or_init(|| crate::store::chromium_passwords("rs3"));
        passwords.iter().map(Vec::as_slice).chain([&b""[..]]).find_map(|password| open_cbc(password, sealed))
    }
}

#[cfg(target_os = "linux")]
fn open_cbc(password: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    use aes::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
    let mut key = [0; 16];
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA1, std::num::NonZeroU32::MIN, b"saltysalt", password, &mut key);
    cbc::Decryptor::<aes::Aes128>::new(&key.into(), &[b' '; 16].into()).decrypt_padded_vec::<Pkcs7>(sealed).ok()
}

#[cfg(windows)]
impl Keys {
    fn new(electron: &Electron) -> Self {
        let key = |profile: &PathBuf| {
            let state: Value = serde_json::from_slice(&fs::read(profile.join("Local State")).ok()?).ok()?;
            let sealed = BASE64.decode(state["os_crypt"]["encrypted_key"].as_str()?).ok()?;
            crate::store::unprotect(sealed.strip_prefix(b"DPAPI")?)
        };
        Self { keys: electron.profiles.iter().filter_map(key).collect() }
    }

    fn open(&self, text: &str) -> Option<Vec<u8>> {
        let sealed = BASE64.decode(text).ok()?;
        let Some(sealed) = sealed.strip_prefix(b"v10") else { return crate::store::unprotect(&sealed) };
        self.keys.iter().find_map(|key| open_gcm(key, sealed))
    }
}

#[cfg(any(windows, test))]
fn open_gcm(key: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    let (nonce, sealed) = sealed.split_at_checked(12)?;
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).ok()?);
    let mut text = sealed.to_vec();
    let length = key.open_in_place(Nonce::try_assume_unique_for_key(nonce).ok()?, Aad::empty(), &mut text).ok()?.len();
    text.truncate(length);
    Some(text)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use serde_json::json;

    /// Closes text as Chromium does without a keyring.
    fn seal(text: &str) -> String {
        use aes::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
        let mut key = [0; 16];
        ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA1, std::num::NonZeroU32::MIN, b"saltysalt", b"peanuts", &mut key);
        let sealed = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &[b' '; 16].into()).encrypt_padded_vec::<Pkcs7>(text.as_bytes());
        BASE64.encode([b"v10", &sealed[..]].concat())
    }

    #[test]
    fn a_text_electron_closed_opens() {
        // Made with OpenSSL from the key Chromium derives when there is no keyring.
        let keys = Keys { keyring: Default::default() };
        assert_eq!(keys.open("djEwXIZdVMUEFiURSVe6z+lvrw==").unwrap(), b"secret");
        assert_eq!(keys.open("djEwAAAA"), None);
    }

    #[test]
    fn a_text_electron_closed_on_windows_opens() {
        use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
        let (key, nonce) = ([7; 32], [9; 12]);
        let mut text = b"secret".to_vec();
        LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).unwrap()).seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut text).unwrap();
        assert_eq!(open_gcm(&key, &[&nonce, &text[..]].concat()).unwrap(), b"secret");
    }

    #[test]
    fn connections_and_settings_come_over() {
        let home = std::env::temp_dir().join(format!("rs3-electron-{}", std::process::id()));
        let write = |name: &str, value: Value| {
            fs::create_dir_all(home.join("userdata")).unwrap();
            fs::write(home.join("userdata").join(name), value.to_string()).unwrap();
        };
        assert!(Electron::at(&home, vec![]).is_none());
        write("client-settings.json", json!({"interfaceFontSize": 15, "sendShortcut": "mod-enter"}));
        write("desktop-settings.json", json!({"wslBackendEnabled": true, "wslDistro": "Debian", "mainWindowBounds": {"x": 1, "y": 2, "width": 900, "height": 700}}));
        write("saved-environments.json", json!({"version": 1, "records": [
            {"environmentId": "old", "label": "Old", "httpBaseUrl": "http://10.0.0.3:3773", "wsBaseUrl": "", "createdAt": "", "lastConnectedAt": null, "encryptedBearerToken": seal("t0")},
            {"environmentId": "cloud", "label": "Cloud", "httpBaseUrl": "https://x", "relayManaged": {}},
        ]}));
        let electron = Electron::at(&home, vec![]).unwrap();
        let found = electron.read();
        assert_eq!(found.environments.len(), 1);
        assert!(found.environments[0].routes[0].1.is_some());
        assert_eq!((found.settings["interfaceFontSize"].as_i64(), found.window.map(|window| window.width)), (Some(15), Some(900.)));
        assert_eq!(found.host, Some(FoundHost { local_environment: true, wsl_enabled: true, wsl_distro: Some("Debian".into()), wsl_only: false }));

        let catalog = json!({"schemaVersion": 1, "targets": [
            {"_tag": "BearerConnectionTarget", "environmentId": "a", "label": "A", "connectionId": "bearer:a"},
            {"_tag": "BearerConnectionTarget", "environmentId": "a", "label": "A", "connectionId": "learned:lan@bearer:a"},
            {"_tag": "SshConnectionTarget", "environmentId": "b", "label": "B", "connectionId": "ssh:b"},
            {"_tag": "BearerConnectionTarget", "environmentId": "c", "label": "C", "connectionId": "bearer:c"},
        ], "profiles": [
            {"_tag": "BearerConnectionProfile", "connectionId": "bearer:a", "httpBaseUrl": "http://10.0.0.1:3773", "wsBaseUrl": ""},
            {"_tag": "BearerConnectionProfile", "connectionId": "learned:lan@bearer:a", "httpBaseUrl": "http://a.lan:3773", "wsBaseUrl": "", "learned": true},
            {"_tag": "SshConnectionProfile", "connectionId": "ssh:b", "target": {"alias": "b", "hostname": "b", "username": "me", "port": null}},
            {"_tag": "BearerConnectionProfile", "connectionId": "bearer:c", "httpBaseUrl": "https://c", "wsBaseUrl": ""},
        ], "credentials": [
            {"connectionId": "bearer:a", "credential": {"_tag": "BearerConnectionCredential", "token": "ta"}},
            {"connectionId": "bearer:c", "credential": {"_tag": "DpopConnectionCredential", "accessToken": "tc", "expiresAtEpochMs": 1}},
        ]});
        write("connection-catalog.json", json!({"version": 1, "encryptedCatalog": seal(&catalog.to_string())}));
        let found = electron.read().environments;
        let rows: Vec<_> = found.iter().map(|known| (known.id.as_str(), known.routes.iter().map(|(route, credential)| (route.address(), credential.is_some())).collect::<Vec<_>>())).collect();
        assert_eq!(rows, [("a", vec![("http://10.0.0.1:3773/", true), ("http://a.lan:3773/", true)]), ("b", vec![]), ("c", vec![("https://c/", false)])]);
        assert_eq!(found[1].via, Some(Via::Ssh(SshTarget { alias: "b".into(), hostname: "b".into(), username: Some("me".into()), port: None })));
        fs::remove_dir_all(home).unwrap();
    }
}
