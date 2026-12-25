//! The Secret Service, provided by GNOME Keyring, KWallet and KeePassXC.
use std::io::ErrorKind;

use futures::executor::block_on;
use oo7::{
    dbus::{Collection, Error, Service, ServiceError},
    zbus,
};

use super::{Vault, VaultError};

type Ask<'a> = &'a dyn Fn() -> bool;

pub(super) struct SecretService {
    service: String,
}

impl SecretService {
    pub fn new(service: &str) -> Self {
        Self { service: service.into() }
    }

    fn attributes<'a>(&'a self, id: &'a str) -> [(&'static str, &'a str); 2] {
        [("service", &self.service), ("credential", id)]
    }

    /// Connects anew each time, so a restarted keyring needs no special care.
    async fn collection(&self, ask: Ask<'_>) -> Result<Collection, VaultError> {
        let service = Service::new().await?;
        let Some(collection) = service.with_alias(Service::DEFAULT_COLLECTION).await? else {
            // Creating one asks the user to choose its password.
            if !ask() {
                return Err(VaultError::Locked);
            }
            return Ok(service.create_collection("Default", Some(Service::DEFAULT_COLLECTION), None).await?);
        };
        if collection.is_locked().await? {
            if !ask() {
                return Err(VaultError::Locked);
            }
            collection.unlock(None).await?;
            if collection.is_locked().await? {
                return Err(VaultError::Locked);
            }
        }
        Ok(collection)
    }
}

impl Vault for SecretService {
    fn load(&self, id: &str, ask: Ask) -> Result<Option<Vec<u8>>, VaultError> {
        block_on(async {
            let items = self.collection(ask).await?.search_items(&self.attributes(id)).await?;
            match items.first() {
                Some(item) => Ok(Some(item.secret().await?.to_vec())),
                None => Ok(None),
            }
        })
    }

    fn save(&self, id: &str, secret: &[u8], ask: Ask) -> Result<(), VaultError> {
        block_on(async {
            let label = format!("{}: {id}", self.service);
            self.collection(ask).await?.create_item(&label, &self.attributes(id), secret, true, None).await?;
            Ok(())
        })
    }

    fn remove(&self, id: &str, ask: Ask) -> Result<(), VaultError> {
        block_on(async {
            for item in self.collection(ask).await?.search_items(&self.attributes(id)).await? {
                item.delete(None).await?;
            }
            Ok(())
        })
    }
}

impl From<Error> for VaultError {
    fn from(error: Error) -> Self {
        match error {
            Error::Dismissed | Error::Service(ServiceError::IsLocked(_)) => Self::Locked,
            Error::ZBus(error) | Error::Service(ServiceError::ZBus(error)) => error.into(),
            error => Self::Failed(error.to_string()),
        }
    }
}

impl From<zbus::Error> for VaultError {
    fn from(error: zbus::Error) -> Self {
        use zbus::fdo::Error as Bus;
        let absent = |name: &str| {
            name.ends_with(".ServiceUnknown") || name.ends_with(".NameHasNoOwner") || name.contains(".Spawn.")
        };
        match &error {
            zbus::Error::InputOutput(io) if io.kind() == ErrorKind::TimedOut => Self::Silent,
            zbus::Error::Address(_) | zbus::Error::InputOutput(_) | zbus::Error::Handshake(_) => {
                Self::Missing(format!("There is no session bus: {error}"))
            }
            zbus::Error::MethodError(name, ..) if absent(name.as_str()) => Self::Missing(error.to_string()),
            zbus::Error::MethodError(name, ..) if name.as_str().ends_with(".NoReply") => Self::Silent,
            zbus::Error::FDO(bus) => match &**bus {
                Bus::ServiceUnknown(_) | Bus::NameHasNoOwner(_) => Self::Missing(error.to_string()),
                Bus::NoReply(_) | Bus::Timeout(_) | Bus::TimedOut(_) => Self::Silent,
                _ => Self::Failed(error.to_string()),
            },
            _ => Self::Failed(error.to_string()),
        }
    }
}

/// The passwords under which Electron apps whose name starts with `app` encrypt their secrets.
pub(crate) fn chromium_passwords(app: &str) -> Vec<Vec<u8>> {
    let read = async {
        let collection = SecretService::new("").collection(&|| true).await?;
        let mut passwords = Vec::new();
        for item in collection.search_items(&[("xdg:schema", "chrome_libsecret_os_crypt_password_v2")]).await? {
            let attributes = item.attributes().await?;
            if attributes.get("application").is_some_and(|name| name.as_str() == app || name.starts_with(&format!("{app} "))) {
                passwords.push(item.secret().await?.to_vec());
            }
        }
        Ok::<_, VaultError>(passwords)
    };
    block_on(read).unwrap_or_default()
}
