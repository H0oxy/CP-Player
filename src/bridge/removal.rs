//! Removal is local to this player session. The HTTP client never supplies
//! a path. While OBS uses the plug-in, leave the current outputs untouched.
use super::{AUDIO, DLL, PLAYER_PORT, dll_path, link, write_dll};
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

pub fn installed() -> bool {
    #[cfg(all(windows, not(test)))]
    {
        super::plugin_dir().is_ok_and(|dir| dll_path(&dir).is_file())
    }
    #[cfg(any(not(windows), test))]
    false
}

// Rebuilding the same Bridge changes PE timestamps and debug identifiers.
// Check the product, source IDs and OBS export in earlier builds too.
fn ours(data: &[u8]) -> bool {
    if data == DLL {
        return true;
    }
    let Some(offset) = data.get(60..64) else {
        return false;
    };
    let pe = u32::from_le_bytes(offset.try_into().unwrap()) as usize;
    let contains = |needle: &[u8]| data.windows(needle.len()).any(|w| w == needle);
    data.starts_with(b"MZ")
        && data
            .get(pe..)
            .is_some_and(|s| s.starts_with(b"PE\0\0\x64\x86"))
        && ((contains(b"Luma Bridge\0")
            && contains(b"Luma: Liquid Glass, canvas positioning and "))
            || (contains(b"CP Player Bridge\0")
                && contains(b"CP Player: Liquid Glass, canvas positioning and ")))
        && contains(b"cp_player_glass\0")
        && contains(b"cp_player_cable\0")
        && contains(b"obs_module_load\0")
}

pub(super) fn checked_file(dir: &Path) -> Result<Option<Vec<u8>>> {
    let path = dll_path(dir);
    for entry in [
        dir.parent().context(crate::i18n::text(
            "Нет папки плагинов",
            "Plug-ins folder not found",
        ))?,
        dir,
        &path,
    ] {
        let meta = match fs::symlink_metadata(entry) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(err).context(crate::i18n::text(
                    "Не удалось проверить папку Bridge",
                    "Could not check the Bridge folder",
                ));
            }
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
            crate::i18n::text(
                "Путь Bridge содержит ссылку. Файлы оставлены на месте",
                "The Bridge path contains a symbolic link. All files were left in place"
            )
        );
        if entry == path {
            ensure!(
                meta.is_file() && meta.len() <= 8 * 1024 * 1024,
                crate::i18n::text(
                    "Неизвестный файл вместо Bridge",
                    "Unexpected file at the Bridge location"
                )
            );
        } else {
            ensure!(
                meta.is_dir(),
                crate::i18n::text(
                    "Проверьте папку плагинов OBS",
                    "Check the OBS plug-ins folder"
                )
            );
        }
    }
    let bytes = fs::read(path).context(crate::i18n::text(
        "Не удалось прочитать файл Bridge",
        "Could not read the Bridge file",
    ))?;
    ensure!(
        ours(&bytes),
        crate::i18n::text(
            "Файл не распознан как Luma Bridge. Файл оставлен без изменений",
            "Could not identify the file as Luma Bridge. The file was left unchanged"
        )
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
        anyhow::bail!(crate::i18n::text(
            "Нужна установленная OBS Studio для Windows",
            "OBS Studio for Windows must be installed"
        ))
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
            crate::i18n::text(
                "Файл Bridge изменился. Удаление отменено",
                "The Bridge file has changed. Removal canceled"
            )
        );
        let path = dll_path(&self.dir);
        if current.is_some() {
            fs::remove_file(&path).context(crate::i18n::text(
                "Закройте OBS и проверьте права на папку Bridge",
                "Close OBS and check the Bridge folder permissions",
            ))?;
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
                write_dll(&self.dir, &path, &bytes, false).context(crate::i18n::text(
                    "Не удалось сохранить настройки и восстановить файл Bridge",
                    "Could not save settings or restore the Bridge file",
                ))?;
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
        crate::i18n::text(
            "Bridge занят другим плеером",
            "Another player is using Bridge"
        )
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
        Ok(()) => e.notice(crate::i18n::text(
            "Luma Bridge удалён",
            "Luma Bridge removed",
        )),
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
            e.notice(crate::tr!(
                "Не удалось удалить Bridge. {err:#}",
                "Could not remove Bridge. {err:#}"
            ));
        }
    }
    e.events.state_changed();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::App;

    #[test]
    fn new_bridge_installs_use_luma_and_existing_scenes_keep_one_dll() {
        use super::super::{bridge_dir, deploy};
        let temp = tempfile::tempdir().unwrap();
        let plugins = temp.path().join("plugins");
        let current = plugins.join("luma-bridge");
        let old = plugins.join("cp-player-bridge");
        assert_eq!(bridge_dir(&plugins).unwrap(), current);
        deploy(&old).unwrap();
        assert_eq!(bridge_dir(&plugins).unwrap(), old);
        deploy(&bridge_dir(&plugins).unwrap()).unwrap();
        assert!(!current.exists());
        assert_eq!(
            std::fs::read(old.join("cp-player-bridge.dll")).unwrap(),
            DLL
        );
        let (app, _) = crate::App::new(temp.path());
        Removal::at(old.clone())
            .unwrap()
            .finish(&mut app.inner.lock())
            .unwrap();
        assert!(!old.exists());
        deploy(&bridge_dir(&plugins).unwrap()).unwrap();
        assert_eq!(std::fs::read(current.join("luma-bridge.dll")).unwrap(), DLL);
    }

    #[test]
    fn removal_can_be_cancelled_and_only_resets_bridge_outputs() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("plugins/luma-bridge");
        super::super::deploy(&dir).unwrap();
        let dll = dll_path(&dir);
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
        let dir = root.path().join("plugins/luma-bridge");
        super::super::deploy(&dir).unwrap();
        let dll = dll_path(&dir);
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

    #[test]
    fn previous_product_name_still_requires_all_bridge_markers() {
        let mut file = vec![0; 64];
        file[..2].copy_from_slice(b"MZ");
        file[60..].copy_from_slice(&64u32.to_le_bytes());
        file.extend_from_slice(b"PE\0\0\x64\x86CP Player Bridge\0CP Player: Liquid Glass, canvas positioning and direct music output\0cp_player_glass\0cp_player_cable\0");
        assert!(!ours(&file));
        file.extend_from_slice(b"obs_module_load\0");
        assert!(ours(&file));
    }

    #[test]
    #[cfg(windows)]
    fn upgrade_replaces_a_legacy_bridge_in_place_without_installing_a_missing_one() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("plugins/cp-player-bridge");
        let path = dll_path(&dir);
        assert!(!super::super::upgrade_existing(&dir).unwrap());
        assert!(!dir.exists());
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, b"unrelated file").unwrap();
        assert!(super::super::upgrade_existing(&dir).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"unrelated file");
        let mut old = vec![0; 64];
        old[..2].copy_from_slice(b"MZ");
        old[60..].copy_from_slice(&64u32.to_le_bytes());
        old.extend_from_slice(b"PE\0\0\x64\x86CP Player Bridge\0CP Player: Liquid Glass, canvas positioning and direct music output\0cp_player_glass\0cp_player_cable\0obs_module_load\0");
        fs::write(&path, old).unwrap();
        assert!(super::super::upgrade_existing(&dir).unwrap());
        assert_eq!(fs::read(&path).unwrap(), DLL);
        assert!(!dir.with_file_name("luma-bridge").exists());
        assert!(!super::super::upgrade_existing(&dir).unwrap());
        let mut newer = DLL.to_vec();
        newer.extend_from_slice(b"newer build");
        fs::write(&path, &newer).unwrap();
        assert!(!super::super::upgrade_existing(&dir).unwrap());
        assert_eq!(fs::read(path).unwrap(), newer);
    }

    #[cfg(windows)]
    #[test]
    fn upgrade_recognizes_the_last_luma_bridge_without_stream_status() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("plugins/luma-bridge");
        fs::create_dir_all(&dir).unwrap();
        let path = dll_path(&dir);
        let mut old = vec![0; 64];
        old[..2].copy_from_slice(b"MZ");
        old[60..].copy_from_slice(&64u32.to_le_bytes());
        old.extend_from_slice(b"PE\0\0\x64\x86Luma Bridge\0Luma: Liquid Glass, canvas positioning and direct music output\0cp_player_glass\0cp_player_cable\0obs_module_load\0obs_source_set_name\0");
        fs::write(&path, old).unwrap();
        assert!(super::super::upgrade_existing(&dir).unwrap());
        assert_eq!(fs::read(path).unwrap(), DLL);
        assert!(!super::super::upgrade_existing(&dir).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn recognizes_rebuilt_bridge_but_refuses_a_change_after_confirmation() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("plugins/luma-bridge");
        super::super::deploy(&dir).unwrap();
        let dll = dll_path(&dir);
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
