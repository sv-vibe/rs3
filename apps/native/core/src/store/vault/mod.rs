//! The operating system's own place for secrets.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::chromium_passwords;
#[cfg(windows)]
pub(crate) use windows::unprotect;

use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum VaultError {
    /// This system has none.
    Missing(String),
    /// The user has not unlocked it, or dismissed the prompt.
    Locked,
    Silent,
    Failed(String),
}

/// `ask` is called before anything that shows a system prompt, and says whether it may be shown.
/// Every method may block for as long as the user leaves a prompt open.
pub(super) trait Vault: Send + 'static {
    fn load(&self, id: &str, ask: &dyn Fn() -> bool) -> Result<Option<Vec<u8>>, VaultError>;
    fn save(&self, id: &str, secret: &[u8], ask: &dyn Fn() -> bool) -> Result<(), VaultError>;
    fn remove(&self, id: &str, ask: &dyn Fn() -> bool) -> Result<(), VaultError>;
}

/// `service` separates this app's entries from others; `directory` is used where the system
/// encrypts secrets but does not keep them.
#[allow(unused_variables)]
pub(super) fn system(service: &str, directory: &Path) -> Box<dyn Vault> {
    #[cfg(target_os = "linux")]
    return Box::new(linux::SecretService::new(service));
    #[cfg(windows)]
    return Box::new(windows::ProtectedFiles::new(directory.join("credentials")));
}
