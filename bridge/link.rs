//! Same-session shared memory, no network listener. Only scalar commands,
//! normalized source geometry and a single producer/consumer stereo FIFO.
use std::sync::atomic::{AtomicU32 as Word, Ordering::SeqCst};
pub const N: usize = 16384;
// This value is an existing saved device ID, not the label in the dock.
pub const AUDIO: &str = "CP Player Bridge";

// setup is still 1 (audio) or 2 (widget) for older plug-ins. The player
// initializes result before publishing setup. Both generations overwrite
// the pending value with a result code between 1 and 5.
pub const PENDING_EN: u32 = u32::MAX;

pub fn source_names(audio: bool, english: bool) -> [&'static std::ffi::CStr; 3] {
    let [ru, en, old] = if audio {
        [c"Luma · Музыка", c"Luma · Music", c"CP Player · Музыка"]
    } else {
        [c"Luma · Виджет", c"Luma · Widget", c"CP Player · Виджет"]
    };
    if english {
        [en, ru, old]
    } else {
        [ru, en, old]
    }
}
#[repr(C)]
pub struct Link {
    pub player: Word,
    pub port: Word,
    pub obs: Word,
    pub api: Word,
    pub shader: Word,
    pub glass: Word,
    pub rendered: Word,
    pub sent: Word,
    pub active: Word,
    pub setup: Word,
    pub result: Word,
    pub seq: Word,
    pub slots: [[Word; 7]; 2],
    pub written: Word,
    pub read: Word,
    pub samples: [Word; N],
}
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileMappingW(
        file: isize,
        sa: usize,
        flags: u32,
        hi: u32,
        lo: u32,
        name: *const u16,
    ) -> isize;
    fn MapViewOfFile(handle: isize, mode: u32, hi: u32, lo: u32, count: usize) -> *mut Link;
    fn CloseHandle(handle: isize) -> i32;
    fn GetTickCount64() -> u64;
}
pub fn now() -> u32 {
    #[cfg(windows)]
    {
        unsafe { GetTickCount64() as u32 }
    }
    #[cfg(not(windows))]
    {
        0
    }
}
pub fn recent(t: &Word) -> bool {
    within(t, 1500)
}
pub fn within(t: &Word, ms: u32) -> bool {
    let v = t.load(SeqCst);
    v != 0 && now().wrapping_sub(v) < ms
}
pub fn get() -> Option<&'static Link> {
    static LINK: std::sync::OnceLock<Option<&'static Link>> = std::sync::OnceLock::new();
    *LINK.get_or_init(|| unsafe { mapping(r"Local\CPPlayerBridge_v1_04") })
}

// Leave the original layout, audio offsets and scene seqlock intact. An old
// plug-in never publishes the second heartbeat, so its status stays unknown.
#[repr(C)]
#[derive(Default)]
pub struct Broadcast {
    pub pulse: Word,
    pub ticket: std::sync::atomic::AtomicU64,
}

impl Broadcast {
    // Called by the separately built OBS plug-in. The ticket is issued once
    // per stream rather than once per heartbeat or per player connection.
    #[allow(dead_code)]
    pub fn publish(&self, active: bool) {
        if !active {
            self.ticket.store(0, SeqCst);
        } else if self.ticket.load(SeqCst) == 0 {
            let started = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            self.ticket.store(started.max(1), SeqCst);
        }
        self.pulse.store(now().max(1), SeqCst);
    }
}

pub fn broadcast() -> Option<&'static Broadcast> {
    static STATUS: std::sync::OnceLock<Option<&'static Broadcast>> = std::sync::OnceLock::new();
    *STATUS.get_or_init(|| unsafe { mapping(r"Local\LumaBroadcast_v1") })
}

// SAFETY: Both peers must use the exact same repr(C) layout for a name,
// consisting exclusively of aligned, zero-initializable atomic words.
unsafe fn mapping<T>(_name: &str) -> Option<&'static T> {
    #[cfg(windows)]
    unsafe {
        let name: Vec<u16> = _name.encode_utf16().chain([0]).collect();
        let size = size_of::<T>();
        let h = CreateFileMappingW(-1, 0, 4, 0, size as u32, name.as_ptr());
        if h == 0 {
            return None;
        }
        let view = MapViewOfFile(h, 6, 0, 0, size).cast::<T>();
        // Keep one handle open for the process lifetime. With only a view
        // left the section can outlive its name and a later peer would
        // open a separate mapping, depending on which app started first.
        if view.is_null() {
            CloseHandle(h);
        }
        view.as_ref()
    }
    #[cfg(not(windows))]
    {
        None
    }
}
