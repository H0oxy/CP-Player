//! Windows credentials scoped to the current user and installation.
use anyhow::Result;
pub(crate) use backend::{delete, read, write};
use serde_json::Value;
use std::path::Path;

#[cfg(all(windows, not(test)))]
mod backend {
    use super::*;
    use anyhow::Context;
    use std::{io, os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*};

    fn target(path: &Path) -> Vec<u16> {
        let prefix = if path.file_name().is_some_and(|s| s == "obs-websocket") {
            "CP Player/OBS/"
        } else if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("donations-"))
        {
            "CP Player/Donations/"
        } else if path.file_name().is_some_and(|s| s == "spotify-account") {
            "CP Player/Spotify/"
        } else {
            "CP Player/Twitch/"
        };
        prefix
            .encode_utf16()
            .chain(path.as_os_str().encode_wide())
            .chain([0])
            .collect()
    }

    fn missing() -> Result<()> {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
            return Err(error.into());
        }
        Ok(())
    }

    pub(crate) fn read(path: &Path) -> Result<Option<Value>> {
        let name = target(path);
        let mut cred = ptr::null_mut();
        // SAFETY: CredReadW initializes the pointer on success. Parse into an owned
        // value before freeing the entire returned allocation, including its blob.
        unsafe {
            if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) == 0 {
                missing()?;
                return Ok(None);
            }
            let len = (*cred).CredentialBlobSize as usize;
            let data = if len == 0 {
                &[][..]
            } else {
                std::slice::from_raw_parts((*cred).CredentialBlob, len)
            };
            let parsed = serde_json::from_slice(data);
            CredFree(cred.cast());
            Ok(Some(parsed.context(crate::i18n::text(
                "Повреждена запись в диспетчере учётных данных Windows",
                "Corrupted entry in Windows Credential Manager",
            ))?))
        }
    }

    pub(crate) fn write(path: &Path, token: &Value) -> Result<()> {
        let mut name = target(path);
        let mut blob = serde_json::to_vec(token)?;
        anyhow::ensure!(
            blob.len() <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize,
            crate::i18n::text(
                "Слишком большая запись для диспетчера учётных данных",
                "Entry too large for Windows Credential Manager"
            )
        );
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: the UTF-16 target and blob stay allocated through this call.
        if unsafe { CredWriteW(&cred, 0) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    pub(crate) fn delete(path: &Path) -> Result<()> {
        let name = target(path);
        // SAFETY: target returns a NUL-terminated UTF-16 name.
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            missing()?;
        }
        Ok(())
    }
}

#[cfg(all(not(windows), not(test)))]
mod backend {
    use super::*;
    pub(crate) fn read(_: &Path) -> Result<Option<Value>> {
        Ok(None)
    }
    pub(crate) fn write(_: &Path, _: &Value) -> Result<()> {
        anyhow::bail!(crate::i18n::text(
            "Нужен диспетчер учётных данных Windows",
            "Windows Credential Manager is required"
        ))
    }
    pub(crate) fn delete(_: &Path) -> Result<()> {
        Ok(())
    }
}

// Tests cannot access the user's Windows credentials, even when run on Windows.
#[cfg(test)]
mod backend {
    use super::*;
    use parking_lot::Mutex;
    use std::{collections::HashMap, path::PathBuf, sync::LazyLock};

    static MOCK: LazyLock<Mutex<HashMap<PathBuf, Value>>> = LazyLock::new(Default::default);

    pub(crate) fn read(path: &Path) -> Result<Option<Value>> {
        Ok(MOCK.lock().get(path).cloned())
    }

    pub(crate) fn write(path: &Path, token: &Value) -> Result<()> {
        anyhow::ensure!(
            !path.with_extension("blocked").exists(),
            "Test credential store unavailable"
        );
        anyhow::ensure!(
            serde_json::to_vec(token)?.len() <= 5 * 512,
            "Test credential exceeds the Windows blob limit"
        );
        MOCK.lock().insert(path.to_owned(), token.clone());
        Ok(())
    }

    pub(crate) fn delete(path: &Path) -> Result<()> {
        MOCK.lock().remove(path);
        Ok(())
    }
}
