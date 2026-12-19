//! A small, explicit set of single-file audio formats. Never hand a viewer
//! page, playlist, local path or redirect to the direct decoder.
use super::*;

fn input(cmd: &mut Command, format: &str) {
    cmd.args(["-max_redirects", "0", "-f", format]);
}

pub fn restrict(cmd: &mut Command, track: &Track) {
    if let Some(format) = track.meta["direct_format"].as_str() {
        input(cmd, format);
    }
}

fn format(page: &str) -> Option<&'static str> {
    if !http(page) || fallback::youtube(page) {
        return None;
    }
    let url = Url::parse(page).ok()?;
    if url.query().is_some()
        || url.fragment().is_some()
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
        "opus" | "ogg" => Some("ogg"),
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
    let mut cmd = command("ffmpeg");
    cmd.args([
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-protocol_whitelist",
        "http,https,tcp,tls,httpproxy",
        "-rw_timeout",
        "3000000",
    ]);
    if !proxy.is_empty() {
        cmd.args(["-http_proxy", proxy]);
    }
    if matches!(format, "wav" | "mp3") {
        cmd.args(["-probesize", "32768", "-analyzeduration", "100000"]);
    }
    input(&mut cmd, format);
    cmd.args([
        "-i",
        page,
        "-map",
        "0:a:0",
        "-frames:a",
        "1",
        "-ac",
        "1",
        "-f",
        "s16le",
        "pipe:1",
    ]);
    let trace = URGENT.try_with(|v| *v).ok().flatten();
    timing(trace, "probe_start");
    let result = timeout(Duration::from_secs(4), cmd.output())
        .await
        .ok()?
        .ok()?;
    timing(trace, "probe_end");
    if !result.status.success() || result.stdout.len() < 2 {
        return None;
    }
    let seconds = duration(&String::from_utf8_lossy(&result.stderr))?;
    let info =
        json!({"url":page,"webpage_url":page,"duration":seconds,"vcodec":"none","acodec":format});
    let mut track = parse_track(&info, proxy).ok()?;
    track.meta["direct_format"] = json!(format);
    Some(track)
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
        for name in ["page.mp3", "other.wav"] {
            assert!(
                probe(&format!("{base}/{name}"), "").await.is_none(),
                "{name}"
            );
        }
        server.abort();
    }

    #[test]
    fn only_dedicated_audio_urls_and_finite_durations() {
        for page in [
            "file:///tmp/x.wav",
            "https://youtu.be/video.mp3",
            "https://x/a.m3u8",
            "https://x/song.mp3?sig=1",
            "https://x/u.mp3/",
            "https://user:pass@x/a.wav",
            "https://soundcloud.com/a/b.ogg",
        ] {
            assert_eq!(format(page), None);
        }
        assert_eq!(format("https://x/track.MP3"), Some("mp3"));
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
