//! Optional plug-in transport. The player never opens the OBS server or reads
//! its configuration. Manual WebSocket settings remain available without it.
#[path = "../bridge/link.rs"]
mod link;
use crate::engine::Engine;
use anyhow::{Context, Result, bail, ensure};
pub use link::AUDIO;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering::SeqCst,
    time::Duration,
};

#[cfg(windows)]
const DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cp-player-bridge.dll"));
#[cfg(not(windows))]
const DLL: &[u8] = &[];

#[cfg(windows)]
fn plugin_dir() -> Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let mut buffer = [0u16; 1024];
    let mut size = size_of_val(&buffer) as u32;
    let key: Vec<u16> = r"SOFTWARE\OBS Studio".encode_utf16().chain([0]).collect();
    // Only the OBS installer key is consulted. No paths from HTTP clients.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            std::ptr::null(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    ensure!(
        result == 0 && size >= 4,
        "Не найдена установленная OBS Studio для Windows"
    );
    let path = PathBuf::from(OsString::from_wide(&buffer[..size as usize / 2 - 1]));
    ensure!(
        path.is_absolute()
            && path.join("bin/64bit/obs64.exe").is_file()
            && path.join("core/obs-websocket/obs-websocket.dll").is_file(),
        "Нужна OBS Studio 33 для Windows x64 со встроенным obs-websocket"
    );
    let plugins = if [
        "portable_mode.txt",
        "portable_mode",
        "portable.txt",
        "portable",
    ]
    .iter()
    .any(|f| path.join(f).is_file())
    {
        path.join("plugins")
    } else {
        PathBuf::from(std::env::var_os("ProgramData").context("Не найдена ProgramData")?)
            .join("obs-studio/plugins")
    };
    Ok(plugins.join("cp-player-bridge"))
}

pub fn install() -> Result<()> {
    #[cfg(windows)]
    {
        deploy(&plugin_dir()?).context(
            "Не удалось установить Bridge. Закройте OBS и проверьте права на папку плагинов",
        )
    }
    #[cfg(not(windows))]
    {
        bail!("Нужна Windows x64")
    }
}

fn deploy(dir: &Path) -> Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let dest = dir.join("cp-player-bridge.dll");
    let existing = dest.try_exists()?;
    if existing {
        let old = std::fs::read(&dest)?;
        if old == DLL {
            return Ok(());
        }
        ensure!(
            old.windows(b"CP Player Bridge".len())
                .any(|x| x == b"CP Player Bridge"),
            "Файл другого плагина уже существует"
        );
    }
    let mut tmp = tempfile::Builder::new()
        .prefix("cp-stage-")
        .tempfile_in(dir)?;
    tmp.write_all(DLL)?;
    tmp.as_file().sync_all()?;
    if existing {
        tmp.persist(&dest)?;
    } else {
        tmp.persist_noclobber(&dest)?;
    }
    ensure!(
        std::fs::read(dest)? == DLL,
        "Проверка установленного плагина не прошла"
    );
    Ok(())
}

pub fn online(e: &Engine) -> bool {
    e.s["obs_bridge"] == true
        && link::get().is_some_and(|l| {
            link::recent(&l.obs)
                && l.port.load(SeqCst) == e.s["port"].as_u64().unwrap_or(8735) as u32
        })
}

pub fn available(e: &Engine) -> bool {
    online(e) && e.obs.bridge["glass"] == true
}

// OBS transforms are in f32. Converting a scaled rectangle back to source
// coordinates can put the far edge a few ULPs beyond the unit interval.
fn normalized_axis(start: f32, length: f32, anchor: f32) -> Option<[f32; 3]> {
    const SLOP: f32 = 0.00001;
    if !(-SLOP..1.).contains(&start)
        || !(0.0..=1.0).contains(&anchor)
        || !(length > 0. && start + length <= 1. + SLOP)
    {
        return None;
    }
    let start = start.max(0.);
    Some([start, length.min(1. - start), anchor])
}

fn read_scene(l: &link::Link) -> Option<(Value, &'static str, bool)> {
    let seq = l.seq.load(SeqCst);
    if !seq.is_multiple_of(2) {
        return None;
    }
    let mut views = Value::Null;
    let mut status = "missing";
    let mut glass = false;
    for (i, slot) in l.slots.iter().enumerate() {
        let code = slot[0].load(SeqCst);
        match code {
            1 | 4 => {
                let [x, w, ax, y, h, ay] =
                    std::array::from_fn(|j| f32::from_bits(slot[1 + j].load(SeqCst)));
                let (Some(x), Some(y)) = (normalized_axis(x, w, ax), normalized_axis(y, h, ay))
                else {
                    // A bad transform still means a source exists. Never offer a duplicate.
                    status = "unsupported";
                    continue;
                };
                views[(i + 1).to_string()] = json!({"x":x,"y":y});
                if status == "missing" {
                    status = "ready";
                }
                glass |= code == 1;
            }
            2 => status = "multiple",
            3 => status = "unsupported",
            5 => status = "hidden",
            _ => {}
        }
    }
    if seq != l.seq.load(SeqCst) {
        return None;
    }
    Some((views, status, glass))
}

// Do not let a second Portable instance write to another player's cable.
static PLAYER_PORT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn sync(e: &mut Engine) {
    let Some(l) = link::get() else { return };
    let port = e.s["port"].as_u64().unwrap_or(8735) as u32;
    if link::recent(&l.player) && l.port.load(SeqCst) != port {
        PLAYER_PORT.store(0, SeqCst);
        if e.obs.status != "busy" {
            e.obs.status = "busy";
            e.obs.bridge = json!({"installed":true});
            e.obs.views = Value::Null;
            e.events.state_changed();
        }
        return;
    }
    if !link::recent(&l.player) {
        l.setup.store(0, SeqCst);
        l.read.store(l.written.load(SeqCst), SeqCst);
    }
    l.port.store(port, SeqCst);
    l.player.store(link::now(), SeqCst);
    PLAYER_PORT.store(port, SeqCst);
    let Some((mut views, mut status, eligible)) = read_scene(l) else {
        return;
    };
    let connected = link::recent(&l.obs);
    let api = connected && l.api.load(SeqCst) == 1;
    let shader = api && l.shader.load(SeqCst) == 1;
    let glass = eligible && shader;
    let requested = glass && e.s["widget_theme"] == "glass";
    l.glass.store(requested as u32, SeqCst);
    let active = link::within(&l.active, 200);
    let audio = e.s["device_stream"] == AUDIO;
    if !api {
        status = "offline";
        views = Value::Null
    }
    if e.s["obs_canvas"] != true {
        views = Value::Null
    }
    let info = json!({"installed":true,"online":connected,"api":api,"shader":shader,"glass":glass,
        "drawing":requested && link::recent(&l.rendered),"audio":audio,"receiving":connected && active});
    if e.obs.bridge != info || e.obs.views != views || e.obs.status != status {
        e.obs.bridge = info;
        e.obs.views = views;
        e.obs.status = status;
        e.events.state_changed();
    }
}

pub enum SourceSetup {
    Ready,
    ExistingWidget,
}

pub async fn setup_source(audio: bool) -> Result<SourceSetup> {
    static SETUP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = SETUP.try_lock().context("Уже идёт настройка OBS")?;
    let label = if audio {
        "CP Player · Музыка"
    } else {
        "CP Player · Виджет"
    };
    let l = link::get().context("Нет соединения с Bridge")?;
    ensure!(
        link::recent(&l.obs),
        "Перезапустите OBS для загрузки Bridge"
    );
    l.result.store(0, SeqCst);
    l.setup.store(if audio { 1 } else { 2 }, SeqCst);
    for _ in 0..80 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        match l.result.load(SeqCst) {
            1 if !audio || link::within(&l.active, 200) => return Ok(SourceSetup::Ready),
            2 => bail!("Остановите трансляцию и запись перед настройкой сцены"),
            3 => bail!("OBS не удалось добавить источник"),
            4 => bail!("Имя «{label}» уже занято другим источником"),
            5 if !audio => return Ok(SourceSetup::ExistingWidget),
            _ => {}
        }
    }
    l.setup.store(0, SeqCst);
    bail!("Проверьте, что источник «{label}» включён в активной сцене OBS")
}

pub struct Sender {
    link: &'static link::Link,
    start: u32,
    port: u32,
    written: u32,
}
impl Sender {
    pub fn open() -> Option<Self> {
        let port = PLAYER_PORT.load(SeqCst);
        if port == 0 {
            return None;
        }
        let l = link::get()?;
        if l.port.load(SeqCst) != port
            || !link::within(&l.active, 100)
            || !link::recent(&l.player)
            || !link::recent(&l.obs)
            || l.written.load(SeqCst).wrapping_sub(l.read.load(SeqCst)) >= 4410
        {
            return None;
        }
        Some(Self {
            link: l,
            start: l.written.load(SeqCst),
            port,
            written: 0,
        })
    }
    // Called on the audio thread. No allocation, I/O or waiting for OBS.
    pub fn send(&mut self, frame: [i16; 2]) {
        let index = self.start.wrapping_add(self.written) as usize % link::N;
        self.link.samples[index].store(
            frame[0] as u16 as u32 | ((frame[1] as u32) << 16),
            std::sync::atomic::Ordering::Relaxed,
        );
        self.written = self.written.wrapping_add(1);
    }
    pub fn flush(&self) -> Option<u64> {
        let l = self.link;
        if self.port != l.port.load(SeqCst)
            || !link::within(&l.active, 100)
            || !link::recent(&l.obs)
        {
            return None;
        }
        let end = self.start.wrapping_add(self.written);
        let read = l.read.load(SeqCst);
        if end.wrapping_sub(read) > 4410 {
            return None;
        }
        if l.written.load(SeqCst) != end {
            l.sent.store(link::now(), SeqCst);
            l.written.store(end, SeqCst);
        }
        Some(self.written.saturating_sub(end.wrapping_sub(read)) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn install_is_idempotent_and_preserves_a_foreign_dll() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("plugins/cp-player-bridge");
        deploy(&dir).unwrap();
        deploy(&dir).unwrap();
        let path = dir.join("cp-player-bridge.dll");
        assert_eq!(std::fs::read(&path).unwrap().as_slice(), DLL);
        std::fs::write(&path, b"foreign").unwrap();
        assert!(deploy(&dir).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"foreign");
    }

    fn test_link() -> &'static link::Link {
        // Only atomic integer fields. Never share test audio with the running OBS.
        let l: Box<link::Link> = unsafe { Box::new_zeroed().assume_init() };
        Box::leak(l)
    }
    #[test]
    fn scene_only_accepts_a_complete_frame_and_uncropped_glass() {
        let l = test_link();
        l.seq.store(1, SeqCst);
        assert!(read_scene(l).is_none());
        l.seq.store(2, SeqCst);
        let slot = &l.slots[0];
        slot[0].store(5, SeqCst);
        assert_eq!(read_scene(l).unwrap().1, "hidden");
        slot[2].store(1f32.to_bits(), SeqCst);
        slot[5].store(1f32.to_bits(), SeqCst);
        slot[0].store(4, SeqCst);
        assert!(!read_scene(l).unwrap().2);
        slot[0].store(1, SeqCst);
        assert!(read_scene(l).unwrap().2);
        slot[2].store(f32::NAN.to_bits(), SeqCst);
        assert!(!read_scene(l).unwrap().2);
    }
    #[test]
    fn scaled_sources_survive_roundoff_but_invalid_ones_never_look_missing() {
        let l = test_link();
        assert_eq!(read_scene(l).unwrap().1, "missing");
        for (i, slot) in l.slots.iter().enumerate() {
            slot[0].store(1, SeqCst);
            // OBS 33.0.3, source 500x440 at (40,70), scale 0.956.
            let over = 1.0f32 + f32::EPSILON;
            slot[2].store(over.to_bits(), SeqCst);
            slot[5].store(over.to_bits(), SeqCst);
            let (views, status, glass) = read_scene(l).unwrap();
            assert_eq!(status, "ready");
            assert!(glass);
            assert_eq!(
                views[(i + 1).to_string()],
                json!({"x":[0.,1.,0.],"y":[0.,1.,0.]})
            );
            for invalid in [f32::NAN, f32::INFINITY, 0., -0.1, 1.005] {
                slot[2].store(invalid.to_bits(), SeqCst);
                assert_eq!(read_scene(l).unwrap(), (Value::Null, "unsupported", false));
            }
            slot[0].store(0, SeqCst);
        }
        assert_eq!(normalized_axis(0.25, 0.7500001, 1.), Some([0.25, 0.75, 1.]));
        assert!(normalized_axis(0.25, 1., 1.).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn only_mixer_acknowledgements_advance_audio_across_ring_wrap() {
        let l = test_link();
        l.active.store(link::now(), SeqCst);
        l.obs.store(link::now(), SeqCst);
        l.read.store(u32::MAX, SeqCst);
        let mut tx = Sender {
            link: l,
            start: u32::MAX,
            port: 0,
            written: 0,
        };
        tx.send([-100, 200]);
        tx.send([1, -1]);
        assert_eq!(tx.flush(), Some(0));
        assert_eq!(l.written.load(SeqCst), 1);
        assert_eq!(l.samples[link::N - 1].load(SeqCst), 0x00c8ff9c);
        assert_eq!(l.samples[0].load(SeqCst), 0xffff0001);
        l.read.store(0, SeqCst);
        assert_eq!(tx.flush(), Some(1));
        l.read.store(1, SeqCst);
        assert_eq!(tx.flush(), Some(2));
        l.port.store(1, SeqCst);
        assert_eq!(tx.flush(), None);
        l.port.store(0, SeqCst);
        l.active.store(0, SeqCst);
        assert_eq!(tx.flush(), None);
    }
}
