//! One player process serves every dock, widget and the Windows tray.
use serde_json::Value;

pub fn valid(value: &Value) -> bool {
    matches!(value.as_str(), Some("ru" | "en" | "auto"))
}

fn resolve(preference: &str, windows_language: u16) -> &'static str {
    match preference {
        "ru" => "ru",
        "en" => "en",
        // LANGID packs the primary language into the low ten bits.
        _ if windows_language == 0 || windows_language & 0x03ff == 0x19 => "ru",
        _ => "en",
    }
}

pub fn language(settings: &Value) -> &'static str {
    #[cfg(all(windows, not(test)))]
    static SYSTEM: std::sync::LazyLock<u16> = std::sync::LazyLock::new(|| unsafe {
        windows_sys::Win32::Globalization::GetUserDefaultUILanguage()
    });
    #[cfg(any(not(windows), test))]
    static SYSTEM: &u16 = &0;
    resolve(settings["language"].as_str().unwrap_or("auto"), *SYSTEM)
}

#[cfg(not(test))]
static ENGLISH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// Independent test players must not change the language of other tests.
#[cfg(test)]
thread_local! {
    static ENGLISH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn activate(settings: &Value) {
    let en = language(settings) == "en";
    #[cfg(not(test))]
    ENGLISH.store(en, std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    ENGLISH.set(en);
}

pub fn is_en() -> bool {
    #[cfg(not(test))]
    return ENGLISH.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    ENGLISH.get()
}

pub fn text(ru: &'static str, en: &'static str) -> &'static str {
    if is_en() { en } else { ru }
}

// Keep both format strings visible to Rust's compile-time format checker.
#[macro_export]
macro_rules! tr {
    ($ru:literal, $en:literal $(, $($args:tt)*)?) => {
        if $crate::i18n::is_en() {
            format!($en $(, $($args)*)?)
        } else {
            format!($ru $(, $($args)*)?)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_uses_windows_display_language_and_manual_choices_win() {
        for id in [0x0419, 0x0819, 0] {
            assert_eq!(resolve("auto", id), "ru");
            assert_eq!(resolve("en", id), "en");
        }
        for id in [0x0409, 0x0809, 0x0407, 0x0411] {
            assert_eq!(resolve("auto", id), "en");
            assert_eq!(resolve("ru", id), "ru");
        }
    }
}
