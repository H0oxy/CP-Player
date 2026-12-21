//! Windows limits a generic credential to 2560 bytes. A DonateX grant can
//! exceed that even for one token. Only the small index is replaced in place.
use crate::vault;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const LIMIT: usize = 5 * 512;
// Leave room for base64 expansion and the two JSON quotes.
const CHUNK: usize = (LIMIT - 2) / 4 * 3;
const MAX_CHUNKS: usize = 32;

#[derive(Serialize, Deserialize)]
struct Parts {
    dx_chunks: usize,
    slot: bool,
}

impl Parts {
    fn parse(value: &Value) -> Result<Option<Self>> {
        if value.get("dx_chunks").is_none() {
            return Ok(None);
        }
        let parts: Self = serde_json::from_value(value.clone()).context(crate::i18n::text(
            "Повреждена запись DonateX",
            "Corrupted DonateX credential",
        ))?;
        ensure!(
            (1..=MAX_CHUNKS).contains(&parts.dx_chunks),
            crate::i18n::text("Повреждена запись DonateX", "Corrupted DonateX credential")
        );
        Ok(Some(parts))
    }

    fn key(&self, path: &Path, i: usize) -> PathBuf {
        path.with_extension(format!("{}-{i}.part", u8::from(self.slot)))
    }

    fn remove(&self, path: &Path) -> Result<()> {
        for i in 0..self.dx_chunks {
            vault::delete(&self.key(path, i))?;
        }
        Ok(())
    }
}

fn is_donatex(path: &Path) -> bool {
    path.file_name().is_some_and(|s| s == "donations-donatex")
}

pub(super) fn read(path: &Path) -> Result<Option<Value>> {
    let Some(value) = vault::read(path)? else {
        return Ok(None);
    };
    if !is_donatex(path) {
        return Ok(Some(value));
    }
    let Some(parts) = Parts::parse(&value)? else {
        return Ok(Some(value));
    };
    let mut bytes = Vec::new();
    for i in 0..parts.dx_chunks {
        let part = vault::read(&parts.key(path, i))?.context(crate::i18n::text(
            "Нет части ключа DonateX",
            "Part of the DonateX key is missing",
        ))?;
        STANDARD.decode_vec(
            part.as_str().context(crate::i18n::text(
                "Повреждён ключ DonateX",
                "Corrupted DonateX key",
            ))?,
            &mut bytes,
        )?;
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn current(path: &Path) -> Result<Option<Parts>> {
    if let Some(previous) = vault::read(path)? {
        return Parts::parse(&previous);
    }
    Ok(None)
}

// Writes and disconnects are serialized by the DonateX session lock. Write
// the inactive slot first so a failed rotation leaves the old pair readable.
pub(super) fn write(path: &Path, value: &Value) -> Result<()> {
    if !is_donatex(path) {
        return vault::write(path, value);
    }
    let old = current(path)?;
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() <= LIMIT {
        vault::write(path, value)?;
    } else {
        ensure!(
            bytes.len() <= MAX_CHUNKS * CHUNK,
            crate::i18n::text(
                "Слишком длинный ключ DonateX",
                "The DonateX key is too long"
            )
        );
        let next = Parts {
            dx_chunks: bytes.len().div_ceil(CHUNK),
            slot: !old.as_ref().is_some_and(|p| p.slot),
        };
        let save = || {
            for (i, chunk) in bytes.chunks(CHUNK).enumerate() {
                vault::write(&next.key(path, i), &json!(STANDARD.encode(chunk)))?;
            }
            vault::write(path, &json!(next))
        };
        if let Err(e) = save() {
            let _ = next.remove(path);
            return Err(e);
        }
    }
    if let Some(previous) = old {
        let _ = previous.remove(path);
    }
    Ok(())
}

pub(super) fn delete(path: &Path) -> Result<()> {
    if is_donatex(path) {
        // Also remove any staged parts left by an interrupted save, even
        // when the index is missing or damaged. Only our reserved keys.
        for slot in [false, true] {
            Parts {
                dx_chunks: MAX_CHUNKS,
                slot,
            }
            .remove(path)?;
        }
    }
    vault::delete(path)
}
