//! Explicit, local YouTube sign-in. No browser path or credentials come from HTTP.
use super::{FORMAT, Track, extract, http, parse_track, string, tool};
use crate::{i18n::text, store::url_key};
use std::{path::PathBuf, time::Duration};
use tokio::time::timeout;

pub(crate) enum Source {
    Browser(&'static str),
    Export(PathBuf),
}

pub(crate) fn watch_url(page: &str) -> Option<String> {
    // Discard all playlist, redirect and tracking parameters before sign-in.
    let key = url_key(page);
    let id = key.strip_prefix("yt:")?;
    http(page).then(|| format!("https://www.youtube.com/watch?v={id}"))
}

impl Source {
    pub(crate) async fn choose(name: &str) -> Result<Option<Self>, &'static str> {
        if name == "file" {
            return tokio::task::spawn_blocking(pick_export)
                .await
                .ok()
                .and_then(Result::ok)
                .map(|path| path.map(Self::Export))
                .ok_or_else(|| {
                    text(
                        "Не удалось открыть окно выбора файла",
                        "Could not open the file picker",
                    )
                });
        }
        ["chrome", "edge", "firefox", "brave", "opera", "vivaldi"]
            .into_iter()
            .find(|&browser| name == browser)
            .map(|browser| Some(Self::Browser(browser)))
            .ok_or_else(|| text("Выберите браузер", "Select a browser"))
    }

    pub(crate) async fn resolve(&self, page: &str, proxy: &str) -> Result<Track, &'static str> {
        let url = watch_url(page).ok_or_else(|| {
            text(
                "Нужна ссылка на видео YouTube",
                "A YouTube video link is required",
            )
        })?;
        // Never use a program from PATH with the user's browser session.
        if !tool("yt-dlp").is_absolute() {
            return Err(text(
                "Нужен встроенный yt-dlp из папки tools",
                "The bundled yt-dlp in tools is required",
            ));
        }
        let jar;
        let mut options = vec![
            "--no-plugin-dirs",
            "--use-extractors",
            "youtube",
            "--no-playlist",
            "-f",
            FORMAT,
        ];
        match self {
            Self::Browser(browser) => options.extend(["--cookies-from-browser", *browser]),
            Self::Export(path) => {
                let path = path.clone();
                let invalid = text(
                    "Выберите cookies.txt в формате Netscape только для youtube.com",
                    "Choose a Netscape cookies.txt file containing only youtube.com cookies",
                );
                jar = tokio::task::spawn_blocking(move || export_copy(path))
                    .await
                    .ok()
                    .flatten()
                    .ok_or(invalid)?;
                options.extend(["--cookies", jar.path().to_str().ok_or(invalid)?]);
            }
        }
        // The helper may include local paths or credential diagnostics in errors.
        // Only fixed messages may reach the panel, log or request history.
        let info = timeout(Duration::from_secs(22), extract(&url, proxy, &options))
            .await
            .map_err(|_| text("YouTube не ответил вовремя", "YouTube timed out"))?
            .map_err(|_| match self {
                Self::Browser(_) => text(
                    "Не удалось войти. Проверьте вход на YouTube и полностью закройте браузер. Если доступ закрыт, выберите cookies.txt.",
                    "Sign-in failed. Check your YouTube login and fully exit the browser. If access is blocked, choose cookies.txt.",
                ),
                Self::Export(_) => text(
                    "YouTube не принял запрос. Проверьте вход и попробуйте свежий файл.",
                    "YouTube did not accept the request. Check your login and try a fresh export.",
                ),
            })?;
        checked_track(&info, &url, proxy).ok_or_else(|| {
            text(
                "YouTube не предоставил доступный поток для этого трека",
                "YouTube did not provide an accessible stream for this track",
            )
        })
    }
}

fn checked_track(info: &serde_json::Value, url: &str, proxy: &str) -> Option<Track> {
    if watch_url(string(info, "webpage_url")).as_deref() != Some(url)
        || !matches!(string(info, "availability"), "public" | "unlisted")
        || info["is_drm"] == true
        || info["has_drm"] == true
    {
        return None;
    }
    let mut track = parse_track(info, proxy).ok()?;
    // Signed URLs are sufficient. Never forward a browser's headers to
    // the decoder, secondary downloader or the OBS clip endpoint.
    track.secondary = None;
    for stream in std::iter::once(&mut track.audio).chain(&mut track.video) {
        stream.headers = stream
            .headers
            .lines()
            .filter(|line| {
                line.split_once(':').is_some_and(|(k, _)| {
                    matches!(
                        k.to_ascii_lowercase().as_str(),
                        "user-agent"
                            | "accept"
                            | "accept-language"
                            | "accept-encoding"
                            | "sec-fetch-mode"
                    )
                })
            })
            .map(|line| format!("{line}\r\n"))
            .collect();
    }
    Some(track)
}

// yt-dlp writes its jar back on exit. Give it a short-lived private working
// copy, never the original export. Reject full browser exports.
fn export_copy(path: PathBuf) -> Option<tempfile::NamedTempFile> {
    use std::io::{Read, Write};
    const LIMIT: u64 = 256 * 1024;
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut data = String::new();
    if file.take(LIMIT + 1).read_to_string(&mut data).ok()? as u64 > LIMIT {
        return None;
    }
    let mut lines = data.trim_start_matches('\u{feff}').lines();
    if !matches!(
        lines.next()?,
        "# Netscape HTTP Cookie File" | "# HTTP Cookie File"
    ) {
        return None;
    }
    let mut rows = Vec::new();
    for line in lines {
        let row = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        if row.starts_with('#') || row.trim().is_empty() {
            continue;
        }
        let domain = row.split_once('\t')?.0.trim_start_matches('.');
        if !(domain == "youtube.com" || domain.ends_with(".youtube.com"))
            || row.split('\t').count() != 7
            || row.contains(['\r', '\0'])
        {
            return None;
        }
        rows.push(line);
    }
    if rows.is_empty() {
        return None;
    }
    let mut file = tempfile::NamedTempFile::new().ok()?;
    file.write_all(b"# Netscape HTTP Cookie File\r\n").ok()?;
    for row in rows {
        write!(file, "{row}\r\n").ok()?;
    }
    Some(file)
}

#[cfg(windows)]
fn pick_export() -> Result<Option<PathBuf>, ()> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::{Win32::UI::Controls::Dialogs::*, core::w};
    let mut buffer = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrTitle: w!("Luma · YouTube · cookies.txt"),
        lpstrFilter: w!("cookies.txt (*.txt)\0*.txt\0"),
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT
            | OFN_EXPLORER,
        ..Default::default()
    };
    // All pointers remain valid for the duration of this synchronous call.
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        return if unsafe { CommDlgExtendedError() } == 0 {
            Ok(None)
        } else {
            Err(())
        };
    }
    let len = buffer.iter().position(|&n| n == 0).ok_or(())?;
    Ok(Some(OsString::from_wide(&buffer[..len]).into()))
}

#[cfg(not(windows))]
fn pick_export() -> Result<Option<PathBuf>, ()> {
    Err(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn youtube_signin_only_accepts_browser_names_and_canonical_videos() {
        for name in ["firefox:Other", "C:\\profile", "edge --proxy", "", "--help"] {
            assert!(Source::choose(name).await.is_err());
        }
        assert!(matches!(
            Source::choose("edge").await,
            Ok(Some(Source::Browser("edge")))
        ));
        let canonical = "https://www.youtube.com/watch?v=abcdefghijk";
        for page in [
            canonical,
            "https://youtu.be/abcdefghijk?list=x",
            "https://music.youtube.com/watch?v=abcdefghijk&x=1",
        ] {
            assert_eq!(watch_url(page).as_deref(), Some(canonical));
        }
        for page in [
            "https://www.youtube.com/redirect?q=https://example.com",
            "https://youtube.com.example.org/watch?v=abcdefghijk",
            "https://user@youtube.com/watch?v=abcdefghijk",
            "https://www.youtube.com:9999/watch?v=abcdefghijk",
            "https://youtu.be/abc",
            "yt:abcdefghijk",
            "ytsearch1:abc",
            "https://soundcloud.com/abcdefghijk",
        ] {
            assert!(watch_url(page).is_none(), "{page}");
        }
    }

    #[test]
    fn youtube_signin_only_uses_private_short_lived_copy_of_youtube_export() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("test.txt");
        let data =
            "# Netscape HTTP Cookie File\n#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tTEST\tfake\n";
        std::fs::write(&original, data).unwrap();
        let jar = export_copy(original.clone()).unwrap();
        let copy = jar.path().to_owned();
        assert!(
            std::fs::read_to_string(&copy)
                .unwrap()
                .contains("#HttpOnly_.youtube.com")
        );
        drop(jar);
        assert!(!copy.exists());
        assert_eq!(std::fs::read_to_string(&original).unwrap(), data);
        for extra in [
            "evil-youtube.com",
            "youtube.com.invalid",
            "google.com",
            "example.org",
        ] {
            std::fs::write(
                &original,
                format!("{data}{extra}\tTRUE\t/\tTRUE\t0\tOTHER\tfake\n"),
            )
            .unwrap();
            assert!(export_copy(original.clone()).is_none());
        }
        for invalid in [
            "# HTTP Cookie File\n",
            "[]",
            "# HTTP Cookie File\n.youtube.com\tTEST",
            &"X".repeat(262145),
        ] {
            std::fs::write(&original, invalid).unwrap();
            assert!(export_copy(original.clone()).is_none());
        }
    }

    #[test]
    fn youtube_signin_discards_sensitive_fields_and_non_public_results() {
        let url = "https://www.youtube.com/watch?v=abcdefghijk";
        let mut info = json!({"availability":"public","webpage_url":url,"cookies":"fake-secret",
            "title":"Test", "http_headers":{"Cookie":"fake-secret","Authorization":"fake-secret","User-Agent":"test"},
            "requested_formats":[{"url":"https://example.test/a","acodec":"aac"},
                {"url":"https://example.test/v","vcodec":"avc1","http_headers":{"coOKIE":"fake-secret"}}]});
        let t = checked_track(&info, url, "").unwrap();
        assert_eq!(t.audio.headers, "User-Agent: test\r\n");
        assert!(t.video.unwrap().headers.is_empty());
        assert!(!t.meta.to_string().contains("fake-secret"));
        assert!(checked_track(&info, "https://www.youtube.com/watch?v=12345678901", "").is_none());
        info["availability"] = json!("private");
        assert!(checked_track(&info, url, "").is_none());
    }
}
