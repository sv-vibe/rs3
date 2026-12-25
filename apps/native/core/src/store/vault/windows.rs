//! Files encrypted by Windows with a key only this user's account can use (DPAPI), which is also
//! what Electron does. The Credential Manager keeps at most 2560 bytes per entry and leaves out
//! logons without a profile, and a credential split over several entries cannot be replaced whole.
use std::{
    fs,
    io::{self, ErrorKind},
    path::PathBuf,
    ptr::{null, null_mut},
    slice,
};

use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_DATA, LocalFree, NTE_BAD_KEY_STATE},
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

use super::{
    super::files::{create_private_dir, name_for, remove_if_present, replace},
    Vault, VaultError,
};

pub(super) struct ProtectedFiles {
    directory: PathBuf,
}

impl ProtectedFiles {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    fn path(&self, id: &str) -> PathBuf {
        self.directory.join(name_for(id))
    }
}

impl Vault for ProtectedFiles {
    fn load(&self, id: &str, _: &dyn Fn() -> bool) -> Result<Option<Vec<u8>>, VaultError> {
        let protected = match fs::read(self.path(id)) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            read => read?,
        };
        match crypt(&protected, id, false) {
            // Damaged, or from before an administrator reset the password: only pairing again helps.
            Err(error)
                if [ERROR_INVALID_DATA as i32, NTE_BAD_KEY_STATE].contains(&error.raw_os_error().unwrap_or(0)) =>
            {
                Ok(None)
            }
            secret => Ok(Some(secret?)),
        }
    }

    fn save(&self, id: &str, secret: &[u8], _: &dyn Fn() -> bool) -> Result<(), VaultError> {
        let protected = crypt(secret, id, true)?;
        create_private_dir(&self.directory)?;
        let temporary = self.directory.join(format!("{}.tmp", uuid::Uuid::new_v4()));
        Ok(replace(&self.path(id), &temporary, &protected, true)?)
    }

    fn remove(&self, id: &str, _: &dyn Fn() -> bool) -> Result<(), VaultError> {
        Ok(remove_if_present(&self.path(id))?)
    }
}

/// Opens what another program of this user has protected without anything bound to it.
pub(crate) fn unprotect(protected: &[u8]) -> Option<Vec<u8>> {
    crypt(protected, "", false).ok()
}

/// `id` is bound into the result, so one credential's file does not pass for another's.
fn crypt(input: &[u8], id: &str, protect: bool) -> io::Result<Vec<u8>> {
    let blob = |bytes: &[u8]| CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr().cast_mut() };
    let (input, bound) = (blob(input), blob(id.as_bytes()));
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    // SAFETY: the inputs outlive the calls, which only read them. On success `output` is a buffer
    // of `cbData` bytes that this function owns and frees once.
    unsafe {
        let done = if protect {
            CryptProtectData(&input, null(), &bound, null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&input, null_mut(), &bound, null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        let bytes = slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}

impl From<io::Error> for VaultError {
    fn from(error: io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}
