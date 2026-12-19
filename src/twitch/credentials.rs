//! Windows credentials belong to the current user and installation directory.
//! Only the migration path reads a legacy JSON file. Never write secrets to it.
use anyhow::{Context, Result};
use serde_json::Value;
use std::{fs, io::ErrorKind, path::Path};

pub(super) use vault::read;

pub(super) fn legacy(path: &Path) -> Result<Option<Value>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let token: Value =
        serde_json::from_slice(&bytes).context("Не удалось прочитать player_token.json")?;
    Ok(token["access_token"]
        .as_str()
        .is_some_and(|s| !s.is_empty())
        .then_some(token))
}

fn remove_legacy(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

pub(super) fn save(path: &Path, token: &Value) -> Result<()> {
    vault::write(path, token)?;
    // Verify that the new entry can be read before deleting the only old copy.
    if path.try_exists()? {
        anyhow::ensure!(
            read(path)?.as_ref() == Some(token),
            "Не удалось проверить сохранение входа Twitch"
        );
        remove_legacy(path).context("Удалите старый player_token.json после проверки входа")?;
    }
    Ok(())
}

pub(super) fn clear(path: &Path) -> Result<()> {
    remove_legacy(path)?;
    vault::delete(path)
}

#[cfg(all(windows, not(test)))]
mod vault {
    use super::*;
    use std::{io, os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*};

    fn target(path: &Path) -> Vec<u16> {
        "CP Player/Twitch/"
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
            Ok(Some(
                parsed.context("Повреждена запись входа Twitch в Windows")?,
            ))
        }
    }

    pub(super) fn write(path: &Path, token: &Value) -> Result<()> {
        let mut name = target(path);
        let mut blob = serde_json::to_vec(token)?;
        anyhow::ensure!(
            blob.len() <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize,
            "Слишком большая запись входа Twitch"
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

    pub(super) fn delete(path: &Path) -> Result<()> {
        let name = target(path);
        // SAFETY: target returns a NUL-terminated UTF-16 name.
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            missing()?;
        }
        Ok(())
    }
}

#[cfg(all(not(windows), not(test)))]
mod vault {
    use super::*;
    pub(crate) fn read(_: &Path) -> Result<Option<Value>> {
        Ok(None)
    }
    pub(super) fn write(_: &Path, _: &Value) -> Result<()> {
        anyhow::bail!("Нужен диспетчер учётных данных Windows")
    }
    pub(super) fn delete(_: &Path) -> Result<()> {
        Ok(())
    }
}

// Tests cannot access the user's Windows credentials, even when run on Windows.
#[cfg(test)]
mod vault {
    use super::*;
    use parking_lot::Mutex;
    use std::{collections::HashMap, path::PathBuf, sync::LazyLock};

    static MOCK: LazyLock<Mutex<HashMap<PathBuf, Value>>> = LazyLock::new(Default::default);

    pub(crate) fn read(path: &Path) -> Result<Option<Value>> {
        Ok(MOCK.lock().get(path).cloned())
    }

    pub(super) fn write(path: &Path, token: &Value) -> Result<()> {
        anyhow::ensure!(
            !path.with_extension("blocked").exists(),
            "Test credential store unavailable"
        );
        MOCK.lock().insert(path.to_owned(), token.clone());
        Ok(())
    }

    pub(super) fn delete(path: &Path) -> Result<()> {
        MOCK.lock().remove(path);
        Ok(())
    }
}
