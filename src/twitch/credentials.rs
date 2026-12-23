//! Windows credentials belong to the current user and installation directory.
//! Only the migration path reads a legacy JSON file. Never write secrets to it.
use anyhow::{Context, Result};
use serde_json::Value;
use std::{fs, io::ErrorKind, path::Path};

use crate::vault;
pub(super) use crate::vault::read;

// Optional for a user's own confidential app. Never store this in
// player.json or the legacy token file. A grant can rotate independently.
pub(super) fn secret(path: &Path, id: &str) -> Result<Option<String>> {
    let saved = vault::read(&path.with_file_name("twitch-client"))?;
    Ok(saved
        .filter(|data| data["client_id"] == id)
        .and_then(|data| data["secret"].as_str().map(str::to_owned)))
}

pub(super) fn set_secret(path: &Path, id: &str, value: &str) -> Result<()> {
    let key = path.with_file_name("twitch-client");
    if value.is_empty() {
        return vault::delete(&key);
    }
    anyhow::ensure!(
        value.len() <= 512 && value.bytes().all(|c| c.is_ascii_graphic()),
        crate::i18n::text(
            "Проверьте Client Secret Twitch",
            "Check the Twitch Client Secret"
        )
    );
    vault::write(&key, &serde_json::json!({"client_id":id, "secret":value}))
}

pub(super) fn legacy(path: &Path) -> Result<Option<Value>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let token: Value = serde_json::from_slice(&bytes).context(crate::i18n::text(
        "Не удалось прочитать player_token.json",
        "Could not read player_token.json",
    ))?;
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
            crate::i18n::text(
                "Не удалось проверить сохранение входа Twitch",
                "Could not verify that your Twitch sign-in was saved"
            )
        );
        remove_legacy(path).context(crate::i18n::text(
            "Удалите старый player_token.json после проверки входа",
            "Delete the old player_token.json after checking your sign-in",
        ))?;
    }
    Ok(())
}

pub(super) fn clear(path: &Path) -> Result<()> {
    remove_legacy(path)?;
    vault::delete(&path.with_file_name("twitch-client"))?;
    vault::delete(path)
}
