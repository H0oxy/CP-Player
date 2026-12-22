//! A small, explicit set of single-file audio formats. Never hand a viewer
//! page, playlist, local path or redirect to the direct decoder.
use super::*;
use crate::media::Prepared;
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader, Lines};
use tokio::process::{Child, ChildStderr};

// Don't park remote connections behind earlier songs, validation or pause.
// Only an immediate start can consume this one-shot decoder.
pub struct Initial(Arc<Mutex<Option<Prepared>>>);

impl Initial {
    fn new(prepared: Prepared) -> Self {
        let slot = Arc::new(Mutex::new(Some(prepared)));
        let weak = Arc::downgrade(&slot);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let Some(slot) = weak.upgrade() {
                slot.lock().take();
            }
        });
        Self(slot)
    }

    pub fn take(&self) -> Option<Prepared> {
        self.0.lock().take()
    }
}

fn input(cmd: &mut Command, format: &str) {
    cmd.args(["-max_redirects", "0", "-f", format]);
    if format == "mov" {
        // M4A must be self-contained. Never follow external data references.
        cmd.args(["-enable_drefs", "0", "-use_absolute_path", "0"]);
    }
}

pub fn restrict(cmd: &mut Command, track: &Track) {
    if let Some(format) = track.meta["direct_format"].as_str() {
        input(cmd, format);
    }
}

pub(crate) fn format(page: &str) -> Option<&'static str> {
    if !http(page) || fallback::youtube(page) {
        return None;
    }
    let url = Url::parse(page).ok()?;
    // A CDN can sign the query. Only the path chooses the fixed demuxer.
    // Send the original, unmodified URL to the decoder and cache.
    if url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !url.has_host()
    {
        return None;
    }
    let domain = host(page);
    for service in ["soundcloud.com", "rutube.ru", "vk.com", "vkvideo.ru"] {
        if domain == service || domain.ends_with(&format!(".{service}")) {
            return None;
        }
    }
    match url.path().rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "wav" => Some("wav"),
        "flac" => Some("flac"),
        "mp3" => Some("mp3"),
        "opus" | "ogg" | "oga" => Some("ogg"),
        "m4a" => Some("mov"),
        "aif" | "aiff" => Some("aiff"),
        _ => None,
    }
}

fn duration(log: &str) -> Option<f64> {
    // On non-seekable Ogg streams FFmpeg may divide compressed silence by
    // the nominal bitrate. This is not a safe duration for request limits.
    if log.contains("Estimating duration from bitrate") {
        return None;
    }
    let stamp = log
        .lines()
        .find_map(|line| line.strip_prefix("  Duration: "))?
        .split_once(',')?
        .0;
    let mut parts = stamp.split(':');
    let (h, m, s) = (
        parts.next()?.parse::<u32>().ok()?,
        parts.next()?.parse::<u32>().ok()?,
        parts.next()?.parse::<f64>().ok()?,
    );
    let seconds = h as f64 * 3600. + m as f64 * 60. + s;
    (seconds.is_finite() && seconds > 0.).then_some(seconds)
}

// An extension alone proves nothing. Require a real decoded frame and a
// finite duration. Fall back to the catalogue on any ambiguity.
pub async fn probe(page: &str, proxy: &str) -> Option<Track> {
    let format = format(page)?;
    let trace = URGENT.try_with(|v| *v).ok().flatten();
    timing(trace, "probe_start");
    let result = timeout(Duration::from_secs(4), decode(page, proxy, format)).await;
    timing(trace, "probe_end");
    result.ok()?
}

fn failed(line: &str) -> bool {
    ["[error]", "[fatal]", "[panic]"]
        .iter()
        .any(|tag| line.contains(tag))
}

async fn open_file(
    page: &str,
    proxy: &str,
    format: &str,
    analysis: bool,
) -> Option<(Track, Child, Lines<BufReader<ChildStderr>>)> {
    let mut cmd = command("ffmpeg");
    if analysis {
        cmd.args(["-filter_threads", "1", "-threads", "1"]);
    }
    cmd.args([
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-loglevel",
        "level+info",
        "-protocol_whitelist",
        "http,https,tcp,tls,httpproxy",
        "-rw_timeout",
        "15000000",
    ]);
    if !proxy.is_empty() {
        cmd.args(["-http_proxy", proxy]);
    }
    if matches!(format, "wav" | "mp3") {
        cmd.args(["-probesize", "32768", "-analyzeduration", "100000"]);
    }
    // For WAV at offset zero a seekable input makes FFmpeg issue another
    // Range request just to return to the first sample after the header.
    if format == "wav" {
        cmd.args(["-seekable", "0"]);
    }
    crate::media::reconnect(&mut cmd);
    input(&mut cmd, format);
    cmd.args(["-i", page, "-map", "0:a:0"]);
    if analysis {
        cmd.args(["-ac", "1", "-ar", "8000", "-t", "48"]);
    } else {
        cmd.args(["-ac", "2", "-ar", "44100"]);
    }
    cmd.args(["-f", "s16le", "pipe:1"]);
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let mut lines = BufReader::new(child.stderr.take()?).lines();
    let mut header = String::new();
    let seconds = loop {
        let line = lines.next_line().await.ok()??;
        if failed(&line) || header.len() + line.len() > 64 * 1024 {
            return None;
        }
        let text = line.strip_prefix("[info] ").unwrap_or(&line);
        header.push_str(text);
        header.push('\n');
        if text.starts_with("  Duration: ") {
            break duration(&header)?;
        }
        if text.starts_with("Stream mapping:") {
            return None;
        }
    };
    let info = json!({"url":page,"webpage_url":page,
        "duration":seconds,"vcodec":"none","acodec":format});
    let mut track = parse_track(&info, proxy).ok()?;
    track.meta["direct_format"] = json!(format);
    Some((track, child, lines))
}

async fn decode(page: &str, proxy: &str, format: &str) -> Option<Track> {
    let (mut track, child, lines) = open_file(page, proxy, format, false).await?;
    let seconds = track.meta["duration"].as_f64()?;
    let errors = tokio::spawn(crate::media::decoder_errors(lines, failed));
    let pcm = Prepared::from_probe(child, errors, seconds).await?;
    track.initial = Some(Initial::new(pcm));
    Some(track)
}

// Keep the first decoded window instead of starting another FFmpeg and
// fetching the same URL again. Use the same fixed demuxer as playback.
pub(crate) async fn sample(
    page: &str,
    proxy: &str,
    format: &'static str,
) -> Option<(Track, Vec<u8>)> {
    let (track, mut child, lines) =
        timeout(Duration::from_secs(4), open_file(page, proxy, format, true))
            .await
            .ok()??;
    let duration = track.meta["duration"].as_f64()?;
    let limit = if duration <= 48. {
        48 * 16000
    } else {
        24 * 16000
    };
    let mut pcm = Vec::with_capacity(limit);
    let mut stdout = child.stdout.take()?.take(limit as u64);
    let read = async {
        stdout.read_to_end(&mut pcm).await.ok()?;
        if pcm.len() == limit && duration > 48. {
            child.kill().await.ok()?;
        } else if !child.wait().await.ok()?.success() {
            return None;
        }
        Some(())
    };
    let (done, errors) = tokio::join!(read, crate::media::decoder_errors(lines, failed));
    done?;
    if pcm.is_empty() || !errors.ok()?.is_empty() {
        return None;
    }
    Some((track, pcm))
}

pub async fn playlist(page: &str, settings: &Value) -> Option<Track> {
    format(page)?;
    allow(page, settings).ok()?;
    let _permit = background_permit(&BACKGROUND).await.ok()?;
    probe(page, string(settings, "music_proxy")).await
}

// Imports store display metadata only. The one-shot decoder stays local
// to this check and signed stream URLs are never added as extra fields.
pub async fn metadata_for_file(page: &str, settings: &Value) -> Option<Value> {
    let track = playlist(page, settings).await?;
    Some(metadata(&track.meta))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "Uses real FFmpeg and loopback HTTP"]
    async fn direct_files_require_audio_and_cannot_redirect() {
        use axum::{Router, response::Redirect, routing::get};
        let files = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let mut router = Router::new()
            .route("/page.mp3", get(|| async { "<html>not audio</html>" }))
            .route(
                "/other.wav",
                get(|| async { Redirect::temporary("/track.wav") }),
            );
        for ext in ["wav", "mp3", "ogg", "opus", "flac"] {
            let name = format!("track.{ext}");
            let path = files.path().join(&name);
            let generated = command("ffmpeg")
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc=r=44100:cl=stereo",
                    "-t",
                    "2",
                ])
                .arg(&path)
                .output()
                .await
                .unwrap();
            assert!(
                generated.status.success(),
                "{}",
                String::from_utf8_lossy(&generated.stderr)
            );
            let data = std::fs::read(path).unwrap();
            router = router.route(&format!("/{name}"), get(move || async move { data }));
        }
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        for ext in ["wav", "mp3", "ogg", "opus", "flac"] {
            let Some(track) = probe(&format!("{base}/track.{ext}"), "").await else {
                // This endpoint has no Range support. Some demuxers cannot
                // report a duration without reading the final page.
                assert!(matches!(ext, "ogg" | "opus"), "{ext}");
                continue;
            };
            let duration = track.meta["duration"].as_f64().unwrap();
            assert!((duration - 2.).abs() < 0.1, "{ext} {duration}");
        }
        for name in [
            "page.mp3",
            "other.wav",
            "other.wav?id=2",
            "page.mp3?sig=abc",
        ] {
            assert!(
                probe(&format!("{base}/{name}"), "").await.is_none(),
                "{name}"
            );
        }
        server.abort();
    }

    #[tokio::test]
    #[ignore = "Uses real FFmpeg and loopback HTTP"]
    async fn signed_files_keep_the_exact_query_but_never_display_it() {
        use axum::{Router, http::Uri, routing::get};
        let files = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let mut router = Router::new();
        for ext in ["wav", "mp3", "m4a", "aiff"] {
            let path = files.path().join(format!("music.{ext}"));
            let mut cmd = command("ffmpeg");
            cmd.args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=400",
                "-t",
                "2",
            ]);
            if ext == "m4a" {
                cmd.args(["-movflags", "+faststart"]);
            }
            assert!(cmd.arg(&path).output().await.unwrap().status.success());
            let data = std::fs::read(path).unwrap();
            router = router.route(
                &format!("/some-track.{ext}"),
                get(move |uri: Uri| async move {
                    assert_eq!(uri.query(), Some("k=a%2Fb&k=secret"));
                    data
                }),
            );
        }
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut s = json!({"music_sites":["127.0.0.1"],"music_max_minutes":1});
        for ext in ["wav", "mp3", "m4a", "aiff"] {
            let url = format!("{base}/some-track.{ext}?k=a%2Fb&k=secret");
            let (meta, track) = vet(&url, &s, true).await.unwrap();
            let track = track.unwrap();
            assert!(track.initial.as_ref().unwrap().take().is_some(), "{ext}");
            assert_eq!(track.audio.url, url);
            assert_eq!(meta["title"], format!("some track.{ext}"));
            assert!(
                (meta["duration"].as_f64().unwrap() - 2.).abs() < 0.1,
                "{ext}"
            );
            let imported = metadata_for_file(&url, &s).await.unwrap();
            assert_eq!(imported["title"], meta["title"]);
            assert_eq!(imported["url"], url);
            assert!(imported.get("direct_format").is_none());
        }
        let url = format!("{base}/some-track.wav?k=a%2Fb&k=secret");
        s["blacklist"] = json!(["some track"]);
        assert!(vet(&url, &s, true).await.is_err());
        s["music_sites"] = json!([]);
        assert!(metadata_for_file(&url, &s).await.is_none());
        assert!(vet(&url, &s, true).await.is_err());
        server.abort();
    }

    #[test]
    fn only_dedicated_audio_urls_and_finite_durations() {
        for page in [
            "file:///tmp/x.wav",
            "https://youtu.be/video.mp3",
            "https://x/a.m3u8",
            "https://x/song?file=test.mp3",
            "https://x/song.mp3#start",
            "https://music.youtube.com/song.mp3?sig=1",
            "https://x/song.m3u8?file=track.wav",
            "https://x/u.mp3/",
            "https://user:pass@x/a.wav",
            "https://soundcloud.com/a/b.ogg",
        ] {
            assert_eq!(format(page), None);
        }
        assert_eq!(format("https://x/track.MP3"), Some("mp3"));
        assert_eq!(format("https://x/song.mp3?sig=1"), Some("mp3"));
        assert_eq!(format("https://x/song.M4A?token=a/b"), Some("mov"));
        assert_eq!(format("https://x/song.aif"), Some("aiff"));
        assert_eq!(
            duration("  Duration: 00:03:02.30, bitrate: 128 kb/s"),
            Some(182.3)
        );
        assert_eq!(duration("  Duration: N/A, start: 0.000"), None);
        assert_eq!(
            duration("Estimating duration from bitrate\n  Duration: 00:00:00.02, start: 0.000"),
            None
        );
    }
}
