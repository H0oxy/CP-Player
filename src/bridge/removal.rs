//! Removal is local to this player session. The HTTP client never supplies
//! a path. While OBS uses the plug-in, leave the current outputs untouched.
use super::{AUDIO, DLL, PLAYER_PORT, link, write_dll};
use crate::engine::Engine;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::Ordering::SeqCst,
    time::{Duration, Instant},
};

const FILE: &str = "cp-player-bridge.dll";

pub fn installed() -> bool {
    #[cfg(all(windows, not(test)))]
    {
        super::plugin_dir().is_ok_and(|dir| dir.join(FILE).is_file())
    }
    #[cfg(any(not(windows), test))]
    false
}

// Rebuilding the same Bridge changes PE timestamps and debug identifiers.
// Check the product, source IDs and OBS export in earlier builds too.
pub(super) fn ours(data: &[u8]) -> bool {
    if data == DLL {
        return true;
    }
    let Some(offset) = data.get(60..64) else {
        return false;
    };
    let pe = u32::from_le_bytes(offset.try_into().unwrap()) as usize;
    data.starts_with(b"MZ")
        && data
            .get(pe..)
            .is_some_and(|s| s.starts_with(b"PE\0\0\x64\x86"))
        && [
            b"CP Player Bridge\0".as_slice(),
            b"CP Player: Liquid Glass, canvas positioning and ",
            b"cp_player_glass\0",
            b"cp_player_cable\0",
            b"obs_module_load\0",
        ]
        .iter()
        .all(|needle| data.windows(needle.len()).any(|w| w == *needle))
}

fn checked_file(dir: &Path) -> Result<Option<Vec<u8>>> {
    let path = dir.join(FILE);
    for entry in [dir.parent().context("Нет папки плагинов")?, dir, &path] {
        let meta = match fs::symlink_metadata(entry) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).context("Не удалось проверить папку Bridge"),
        };
        #[cfg(windows)]
        let linked = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
        };
        #[cfg(not(windows))]
        let linked = meta.is_symlink();
        ensure!(
            !linked,
            "Путь Bridge содержит ссылку. Файлы оставлены на месте"
        );
        if entry == path {
            ensure!(
                meta.is_file() && meta.len() <= 8 * 1024 * 1024,
                "Неизвестный файл вместо Bridge"
            );
        } else {
            ensure!(meta.is_dir(), "Проверьте папку плагинов OBS");
        }
    }
    let bytes = fs::read(path).context("Не удалось прочитать файл Bridge")?;
    ensure!(
        ours(&bytes),
        "Файл не распознан как CP Player Bridge. Удаление отменено"
    );
    Ok(Some(bytes))
}

pub struct Removal {
    dir: PathBuf,
    original: Option<Vec<u8>>,
    retry_since: Option<Instant>,
}

impl Removal {
    pub fn prepare() -> Result<Self> {
        #[cfg(all(windows, not(test)))]
        return Self::at(super::plugin_dir()?);
        #[cfg(any(not(windows), test))]
        anyhow::bail!("Нужна установленная OBS Studio для Windows")
    }

    fn at(dir: PathBuf) -> Result<Self> {
        let original = checked_file(&dir)?;
        Ok(Self {
            dir,
            original,
            retry_since: None,
        })
    }

    pub fn request(self, e: &mut Engine) -> Result<bool> {
        check_owner(e)?;
        self.start(e, running())
    }

    fn start(self, e: &mut Engine, live: bool) -> Result<bool> {
        if live {
            e.obs.removal = Some(self);
            e.obs.changed.notify_one();
            e.events.state_changed();
            Ok(true)
        } else {
            self.finish(e)?;
            Ok(false)
        }
    }

    fn finish(&self, e: &mut Engine) -> Result<()> {
        check_owner(e)?;
        let current = checked_file(&self.dir)?;
        ensure!(
            current == self.original,
            "Файл Bridge изменился. Удаление отменено"
        );
        let path = self.dir.join(FILE);
        if current.is_some() {
            fs::remove_file(&path).context("Закройте OBS и проверьте права на папку Bridge")?;
        }
        let previous = e.s.clone();
        e.s["obs_bridge"] = json!(false);
        if e.s["widget_theme"] == "glass" {
            e.s["widget_theme"] = json!("island");
        }
        if e.s["device_stream"] == AUDIO {
            e.s["device_stream"] = json!("");
        }
        if e.s != previous
            && let Err(err) = e.try_save_settings()
        {
            e.s = previous;
            if let Some(bytes) = current {
                write_dll(&self.dir, &path, &bytes, false)
                    .context("Не удалось сохранить настройки и восстановить файл Bridge")?;
            }
            return Err(err);
        }
        if current.is_some() {
            // Never recurse: preserve every other file in the plug-in directory.
            let _ = fs::remove_dir(&self.dir);
        }
        disconnect(e);
        e.obs.bridge = Value::Null;
        e.obs.views = Value::Null;
        e.obs.status = "";
        e.obs.changed.notify_one();
        e.wake();
        Ok(())
    }
}

fn check_owner(e: &Engine) -> Result<()> {
    let port = e.s["port"].as_u64().unwrap_or(8735) as u32;
    let other_player = !cfg!(test)
        && link::get().is_some_and(|l| link::recent(&l.player) && l.port.load(SeqCst) != port);
    ensure!(
        e.obs.status != "busy" && !other_player,
        "Bridge занят другим плеером"
    );
    Ok(())
}

fn running() -> bool {
    link::get().is_some_and(|l| link::recent(&l.obs))
}

fn disconnect(e: &Engine) {
    if cfg!(test) {
        return;
    }
    let port = e.s["port"].as_u64().unwrap_or(8735) as u32;
    if PLAYER_PORT
        .compare_exchange(port, 0, SeqCst, SeqCst)
        .is_ok()
        && let Some(l) = link::get()
        && l.port.load(SeqCst) == port
    {
        l.glass.store(0, SeqCst);
        l.setup.store(0, SeqCst);
        l.player.store(0, SeqCst);
    }
}

// OBS clears its heartbeat just before Windows releases the DLL.
pub fn poll_removal(e: &mut Engine) {
    if running() {
        return;
    }
    let Some(mut pending) = e.obs.removal.take() else {
        return;
    };
    match pending.finish(e) {
        Ok(()) => e.notice("CP Player Bridge удалён"),
        Err(err) => {
            if err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| matches!(io.raw_os_error(), Some(5 | 32 | 33)))
                && pending
                    .retry_since
                    .get_or_insert_with(Instant::now)
                    .elapsed()
                    < Duration::from_secs(3)
            {
                e.obs.removal = Some(pending);
                return;
            }
            e.notice(format!("Не удалось удалить Bridge. {err:#}"));
        }
    }
    e.events.state_changed();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::App;

    #[test]
    fn removal_can_be_cancelled_and_only_resets_bridge_outputs() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("plugins/cp-player-bridge");
        super::super::deploy(&dir).unwrap();
        let dll = dir.join(FILE);
        let other = dir.join("other.txt");
        fs::write(&other, "keep").unwrap();
        let (app, _) = App::new(root.path());
        let mut e = app.inner.lock();
        e.s["obs_canvas"] = json!(true);
        e.s["obs_bridge"] = json!(true);
        e.s["device_self"] = json!("Headphones");
        e.s["device_stream"] = json!(AUDIO);
        e.s["widget_theme"] = json!("glass");
        let before = e.s.clone();
        let pending = Removal::at(dir.clone()).unwrap();
        assert!(pending.start(&mut e, true).unwrap());
        assert!(e.obs.removal.take().is_some());
        assert!(dll.is_file());
        assert_eq!(e.s, before);
        e.obs.status = "busy";
        assert!(Removal::at(dir.clone()).unwrap().finish(&mut e).is_err());
        assert!(dll.is_file());
        e.obs.status = "";
        assert!(
            !Removal::at(dir.clone())
                .unwrap()
                .start(&mut e, false)
                .unwrap()
        );
        assert!(!dll.exists());
        assert_eq!(fs::read_to_string(other).unwrap(), "keep");
        let saved = crate::store::settings(root.path());
        assert_eq!(saved["obs_bridge"], false);
        assert_eq!(saved["widget_theme"], "island");
        assert_eq!(saved["device_stream"], "");
        assert_eq!(saved["device_self"], "Headphones");
        assert_eq!(saved["obs_canvas"], true);
        e.s["device_stream"] = json!("Speakers");
        e.s["widget_theme"] = json!("ticket");
        Removal::at(dir).unwrap().finish(&mut e).unwrap();
        assert_eq!(e.s["device_stream"], "Speakers");
        assert_eq!(e.s["widget_theme"], "ticket");
    }

    #[test]
    fn removal_restores_the_dll_if_settings_cannot_be_saved_and_refuses_replacements() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("plugins/cp-player-bridge");
        super::super::deploy(&dir).unwrap();
        let dll = dir.join(FILE);
        let (app, _) = App::new(root.path());
        let mut e = app.inner.lock();
        e.s["obs_bridge"] = json!(true);
        e.dir = dir.join("not-a-folder");
        fs::write(&e.dir, "keep").unwrap();
        let pending = Removal::at(dir.clone()).unwrap();
        assert!(pending.finish(&mut e).is_err());
        assert_eq!(e.s["obs_bridge"], true);
        assert_eq!(fs::read(&dll).unwrap(), DLL);
        fs::write(&dll, b"CP Player Bridge").unwrap();
        assert!(Removal::at(dir).is_err());
        assert!(pending.finish(&mut e).is_err());
        assert_eq!(fs::read(&dll).unwrap(), b"CP Player Bridge");
    }

    #[cfg(windows)]
    #[test]
    fn recognizes_rebuilt_bridge_but_refuses_a_change_after_confirmation() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("plugins/cp-player-bridge");
        super::super::deploy(&dir).unwrap();
        let dll = dir.join(FILE);
        let (app, _) = App::new(root.path());
        let pending = Removal::at(dir).unwrap();
        let mut older = DLL.to_vec();
        let pos = u32::from_le_bytes(older[60..64].try_into().unwrap()) as usize;
        older[pos + 8] ^= 1;
        assert!(ours(&older));
        fs::write(&dll, &older).unwrap();
        assert!(pending.finish(&mut app.inner.lock()).is_err());
        assert_eq!(fs::read(dll).unwrap(), older);
    }
}
