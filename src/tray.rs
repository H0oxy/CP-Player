//! Скрытое окно для меню и уведомлений Windows. Цикл живёт в отдельном потоке.
use crate::i18n::text;
use anyhow::{Result, ensure};
use std::{
    io,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const CLASS: *const u16 = w!("CP_Player_Tray");
const ICON_EVENT: u32 = WM_APP + 1;
const ACTION: u32 = WM_APP + 2;
const RESTORE: u32 = WM_APP + 3;
const OPEN: usize = 1;
const COPY_PANEL: usize = 2;
const COPY_WIDGET: usize = 3;
const EXIT: usize = 4;
const GUIDE: usize = 5;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn open_url(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://") {
        unsafe {
            ShellExecuteW(
                null_mut(),
                w!("open"),
                wide(url).as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
        }
    }
}

fn copy(hwnd: HWND, text: &str) {
    const CF_UNICODETEXT: u32 = 13;
    let data = wide(text);
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, data.len() * size_of::<u16>());
        if mem.is_null() {
            return;
        }
        let dest = GlobalLock(mem).cast::<u16>();
        if !dest.is_null() {
            dest.copy_from_nonoverlapping(data.as_ptr(), data.len());
            GlobalUnlock(mem);
            if OpenClipboard(hwnd) != 0 {
                let ok = EmptyClipboard() != 0 && !SetClipboardData(CF_UNICODETEXT, mem).is_null();
                CloseClipboard();
                if ok {
                    return; // Windows теперь владеет памятью.
                }
            }
        }
        GlobalFree(mem);
    }
}

// Ресурс 101 в build.rs общий для Проводника, ярлыков и трея.
fn icon(instance: HINSTANCE, size: i32) -> HICON {
    unsafe { LoadImageW(instance, 101usize as *const u16, IMAGE_ICON, size, size, 0) }
}

// Передаём выбор в основной цикл. В оконной процедуре нет ссылок на
// состояние Rust, даже если Windows повторно вошла в неё во время меню.
unsafe extern "system" fn dispatch(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            ICON_EVENT => match lp as u32 {
                WM_LBUTTONUP | NIN_BALLOONUSERCLICK => {
                    PostMessageW(hwnd, ACTION, OPEN, 0);
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    PostMessageW(hwnd, ACTION, 0, 0);
                }
                _ => {}
            },
            WM_CLOSE => PostQuitMessage(0),
            WM_ENDSESSION if wp != 0 => PostQuitMessage(0),
            _ if msg >= 0xc000 && msg == GetWindowLongW(hwnd, GWL_USERDATA) as u32 => {
                PostMessageW(hwnd, RESTORE, 0, 0);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    0
}

fn popup(hwnd: HWND, menu: HMENU) -> usize {
    let mut pt = POINT::default();
    unsafe {
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        choice as usize
    }
}

struct Tray {
    instance: HINSTANCE,
    data: NOTIFYICONDATAW,
    menu: HMENU,
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            if !self.data.hWnd.is_null() {
                Shell_NotifyIconW(NIM_DELETE, &self.data);
                DestroyWindow(self.data.hWnd);
            }
            if !self.menu.is_null() {
                DestroyMenu(self.menu);
            }
            if !self.data.hIcon.is_null() {
                DestroyIcon(self.data.hIcon);
            }
            UnregisterClassW(CLASS, self.instance);
        }
    }
}

fn field<const N: usize>(text: &str) -> [u16; N] {
    let mut out = [0; N];
    for (dest, c) in out[..N - 1].iter_mut().zip(text.encode_utf16()) {
        *dest = c;
    }
    out
}

impl Tray {
    fn new() -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(dispatch),
                hInstance: instance,
                lpszClassName: CLASS,
                ..Default::default()
            };
            ensure!(RegisterClassW(&class) != 0, io::Error::last_os_error());
            let hwnd = CreateWindowExW(
                0,
                CLASS,
                w!("Luma"),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            let tray = Self {
                instance,
                menu: CreatePopupMenu(),
                data: NOTIFYICONDATAW {
                    cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: hwnd,
                    uID: 1,
                    uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
                    uCallbackMessage: ICON_EVENT,
                    hIcon: icon(instance, GetSystemMetrics(SM_CXSMICON)),
                    szTip: field("Luma"),
                    ..Default::default()
                },
            };
            ensure!(
                !hwnd.is_null() && !tray.menu.is_null() && !tray.data.hIcon.is_null(),
                text(
                    "Не удалось создать значок Luma",
                    "Could not create the Luma tray icon"
                )
            );
            let restore = RegisterWindowMessageW(w!("TaskbarCreated"));
            SetWindowLongW(hwnd, GWL_USERDATA, restore as i32);
            tray.update_menu()?;
            Ok(tray)
        }
    }

    // Windows keeps menu strings until explicitly changed. Refresh on open
    // so the dock can switch languages while the player keeps running.
    fn update_menu(&self) -> Result<()> {
        let labels = [
            (OPEN, text("Открыть панель", "Open dock")),
            (
                COPY_PANEL,
                text("Скопировать ссылку панели", "Copy dock URL"),
            ),
            (
                COPY_WIDGET,
                text("Скопировать ссылку виджета", "Copy widget URL"),
            ),
            (GUIDE, text("Руководство", "User guide")),
            (0, ""),
            (EXIT, text("Выход", "Quit")),
        ];
        unsafe {
            let new = GetMenuItemCount(self.menu) == 0;
            for (id, label) in labels {
                let flags = if id == 0 { MF_SEPARATOR } else { MF_STRING };
                let ok = if new {
                    AppendMenuW(self.menu, flags, id, wide(label).as_ptr())
                } else if id != 0 {
                    ModifyMenuW(
                        self.menu,
                        id as u32,
                        flags | MF_BYCOMMAND,
                        id,
                        wide(label).as_ptr(),
                    )
                } else {
                    continue;
                };
                ensure!(ok != 0, io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn show(&self, panel: Option<&str>) -> Result<()> {
        // A disabled balloon notification must not prevent tray registration.
        for attempt in 0..4 {
            if unsafe { Shell_NotifyIconW(NIM_ADD, &self.data) } != 0 {
                break;
            }
            ensure!(
                attempt < 3,
                crate::tr!(
                    "Не удалось показать значок Luma: {}",
                    "Could not show the Luma tray icon: {}",
                    io::Error::last_os_error()
                )
            );
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        if let Some(panel) = panel {
            let mut data = self.data;
            data.uFlags = NIF_INFO;
            data.dwInfoFlags = NIIF_INFO;
            data.szInfoTitle = field(text("Luma работает", "Luma is running"));
            data.szInfo = field(&crate::tr!("Панель для OBS: {panel}", "OBS dock: {panel}"));
            data.Anonymous.uTimeout = 6000;
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
        }
        Ok(())
    }

    fn pump(&self, panel: &str, widget: &str) -> Result<()> {
        let hwnd = self.data.hWnd;
        let mut msg = MSG::default();
        loop {
            match unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } {
                -1 => return Err(io::Error::last_os_error().into()),
                0 => return Ok(()),
                _ => {}
            }
            match msg.message {
                RESTORE if msg.hwnd == hwnd => {
                    // При смене DPI Windows тоже рассылает TaskbarCreated,
                    // но значок может оставаться в трее.
                    if unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data) } == 0 {
                        self.show(None)?;
                    }
                }
                ACTION if msg.hwnd == hwnd => {
                    let id = if msg.wParam == 0 {
                        self.update_menu()?;
                        popup(hwnd, self.menu)
                    } else {
                        msg.wParam
                    };
                    match id {
                        OPEN => open_url(panel),
                        COPY_PANEL => copy(hwnd, panel),
                        COPY_WIDGET => copy(hwnd, widget),
                        GUIDE => {
                            let base = panel.trim_end_matches("/panel");
                            open_url(&format!("{base}/guide?lang={}", text("ru", "en")));
                        }
                        EXIT => return Ok(()),
                        _ => {}
                    }
                }
                _ => unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                },
            }
        }
    }
}

pub fn run(base: &str, show_message: bool) -> Result<()> {
    let tray = Tray::new()?;
    let panel = format!("{base}/panel");
    tray.show(show_message.then_some(&panel))?;
    tray.pump(&panel, &format!("{base}/widget"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::*;

    static WINDOW_CLASS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn embedded_icon_has_transparent_corners_and_moon_above_the_island() {
        unsafe {
            let handle = icon(GetModuleHandleW(null()), 64);
            assert!(!handle.is_null());
            let mut info = ICONINFO::default();
            assert_ne!(GetIconInfo(handle, &mut info), 0);
            let mut bmp = BITMAPINFO::default();
            bmp.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bmp.bmiHeader.biWidth = 64;
            bmp.bmiHeader.biHeight = -64;
            bmp.bmiHeader.biPlanes = 1;
            bmp.bmiHeader.biBitCount = 32;
            let dc = GetDC(null_mut());
            let mut pixels = [0u32; 4096];
            let rows = GetDIBits(
                dc,
                info.hbmColor,
                0,
                64,
                pixels.as_mut_ptr().cast(),
                &mut bmp,
                DIB_RGB_COLORS,
            );
            ReleaseDC(null_mut(), dc);
            DeleteObject(info.hbmColor);
            DeleteObject(info.hbmMask);
            DestroyIcon(handle);
            assert_eq!(rows, 64);
            assert_eq!(pixels[0] >> 24, 0);
            let moon = pixels[11 * 64 + 40].to_be_bytes();
            assert!(moon.iter().all(|&v| v > 200));
            let island = pixels[49 * 64 + 28].to_be_bytes();
            assert!(island[0] >= 250);
            assert!(island[1..].iter().all(|&v| v < 25));
        }
    }

    #[test]
    fn menu_and_exit_without_opening_a_browser() {
        let _lock = WINDOW_CLASS.lock().unwrap();
        let tray = Tray::new().unwrap();
        unsafe {
            assert_eq!(GetMenuItemCount(tray.menu), 6);
            crate::i18n::activate(&serde_json::json!({"language":"en"}));
            tray.update_menu().unwrap();
            let mut title = [0; 64];
            let n = GetMenuStringW(tray.menu, OPEN as u32, title.as_mut_ptr(), 64, MF_BYCOMMAND);
            assert_eq!(String::from_utf16_lossy(&title[..n as usize]), "Open dock");
            assert_eq!(GetMenuItemID(tray.menu, 3), GUIDE as u32);
            assert_eq!(GetMenuItemCount(tray.menu), 6);
            assert_eq!(GetMenuItemID(tray.menu, 5), EXIT as u32);
            assert_ne!(PostMessageW(tray.data.hWnd, ACTION, EXIT, 0), 0);
        }
        tray.pump("", "").unwrap();
        drop(tray);
        // Повторная регистрация проверяет освобождение окна и класса.
        drop(Tray::new().unwrap());
    }

    #[test]
    #[ignore = "Требуется запущенный Проводник Windows"]
    fn register_restore_and_close() {
        let _lock = WINDOW_CLASS.lock().unwrap();
        let tray = Tray::new().unwrap();
        tray.show(None).unwrap();
        unsafe {
            assert_ne!(PostMessageW(tray.data.hWnd, RESTORE, 0, 0), 0);
            assert_ne!(PostMessageW(tray.data.hWnd, WM_CLOSE, 0, 0), 0);
        }
        tray.pump("", "").unwrap();
        assert_ne!(unsafe { Shell_NotifyIconW(NIM_MODIFY, &tray.data) }, 0);
    }
}
