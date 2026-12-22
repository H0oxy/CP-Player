use super::*;
use axum::{
    Router,
    http::{HeaderMap, StatusCode, header::*},
    routing::get,
};

#[tokio::test]
async fn playback_keeps_only_the_two_edges_and_reuses_them_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = Profiles::load(dir.path());
    let url = "https://example.test/recording?token=private";
    let key = url_key(url);
    let mut tap = db.capture(&key, 57.).unwrap();
    let second = |value: i16| value.to_le_bytes().repeat(44100 * 2);
    let low = second(777);
    let high = second(-456);
    for sec in 0..57 {
        let bytes = if sec < 24 { &low } else { &high };
        for chunk in bytes.chunks(8191) {
            tap.feed(chunk);
        }
    }
    assert!(tap.complete(57.));
    assert!(!tap.complete(60.));
    let (a, b) = tap.windows();
    assert_eq!(a, 777i16.to_le_bytes().repeat(24 * 8000));
    assert_eq!(b.unwrap(), (-456i16).to_le_bytes().repeat(24 * 8000));
    let mut tap = db.capture(&key, 12.).unwrap();
    let chord = synthetic([261.63, 329.63, 392.], 120, 0, 0);
    for n in 0..44100 * 12 {
        let i = n * 8000 / 44100 * 2;
        tap.feed(&[chord[i], chord[i + 1], chord[i], chord[i + 1]]);
    }
    db.learn(key.clone(), 12., tap);
    db.shutdown().await;
    let text = std::fs::read_to_string(dir.path().join("mix-profiles-v1.json")).unwrap();
    assert!(!text.contains("private") && !text.contains("example.test"));
    let fresh = Profiles::load(dir.path());
    let profile = fresh.get(&key, 12.).unwrap();
    assert_eq!(profile.bpm, Some(120));
    assert_eq!(profile.key, Some((8, 'B')));
    assert!(fresh.capture(&key, 12.).is_none());
    assert!(fresh.get(&key, 14.).is_none());
    fresh.learn("incomplete".into(), 12., Capture::new());
    fresh.shutdown().await;
    assert!(fresh.get("incomplete", 12.).is_none());
}

fn long_song() -> Vec<u8> {
    let notes = [261.63, 329.63, 392.];
    let mut pcm = synthetic(notes, 120, 2, 0);
    for _ in 0..10 {
        pcm.extend(synthetic(notes, 120, 0, 0));
    }
    pcm.extend(synthetic(notes, 120, 0, 3));
    wav(&pcm)
}

#[tokio::test]
async fn concurrent_ranges_skip_the_middle_and_reject_mismatched_versions() {
    use std::io::{Read, Seek, SeekFrom};
    let song = Arc::new(long_song());
    let len = song.len() as u64;
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let server = Router::new().route(
        "/{name}",
        get(
            move |axum::extract::Path(name): axum::extract::Path<String>, headers: HeaderMap| {
                let song = song.clone();
                let barrier = barrier.clone();
                async move {
                    let edge = if name == "changed" {
                        768 * 1024
                    } else {
                        len * 35 / 149 + 32768
                    };
                    assert_eq!(headers[ACCEPT_ENCODING], "identity");
                    assert_eq!(headers[REFERER], "https://music.test/");
                    let suffix = match headers[RANGE].to_str().unwrap() {
                        s if s == format!("bytes=0-{}", edge - 1) => false,
                        "bytes=-786432" => true,
                        s => {
                            assert_eq!(s, format!("bytes={}-{}", len - edge, len - 1));
                            true
                        }
                    };
                    barrier.wait().await;
                    let tag = if suffix && name == "changed" {
                        "v2"
                    } else {
                        "v1"
                    };
                    let start = if suffix { len - edge } else { 0 };
                    let end = start + edge;
                    let range = if name == "bad" {
                        "bytes 0-5/6".to_owned()
                    } else {
                        format!("bytes {start}-{}/{len}", end - 1)
                    };
                    (
                        StatusCode::PARTIAL_CONTENT,
                        [(CONTENT_RANGE, range), (ETAG, tag.to_owned())],
                        song[start as usize..end as usize].to_vec(),
                    )
                }
            },
        ),
    );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
    let pool = ranges::Pool::default();
    let fetch = async |name: &str, size| {
        pool.fetch(
            &format!("http://{addr}/{name}"),
            "Referer: https://music.test/\r\nRange: bytes=0-\r\n",
            "",
            149.,
            size,
            false,
        )
        .await
    };
    let mut parts = fetch("ok", Some(len)).await.unwrap();
    parts.seek(SeekFrom::Start(len / 2)).unwrap();
    assert!(parts.read_exact(&mut [0]).is_err());
    parts.rewind().unwrap();
    let profile = native::analyze(parts, 149.).unwrap();
    assert_eq!(profile.bpm, Some(120));
    assert_eq!(profile.key, Some((8, 'B')));
    assert_eq!((profile.intro, profile.outro), (Some(20), Some(34)));
    assert!(fetch("changed", None).await.is_none());
    assert!(fetch("bad", Some(len)).await.is_none());
    task.abort();
}

#[tokio::test]
#[ignore = "Checks FFmpeg fallback against a loopback server without finite ranges."]
async fn refused_range_falls_back_to_ffmpeg() {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    let hits = Arc::new(AtomicUsize::new(0));
    let requests = hits.clone();
    let data = wav(&synthetic([261.63, 329.63, 392.], 120, 0, 0));
    let server = Router::new().route(
        "/track.wav",
        get(move |headers: HeaderMap| {
            let bytes = data.clone();
            requests.fetch_add(1, Relaxed);
            async move {
                if headers.get(RANGE).is_some_and(|s| s != "bytes=0-") {
                    (StatusCode::RANGE_NOT_SATISFIABLE, Vec::new())
                } else {
                    (StatusCode::OK, bytes)
                }
            }
        }),
    );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/track.wav", socket.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let pool = ranges::Pool::default();
    let cache = Cache::new(dir.path());
    let meta = json!({"url":url,"duration":12});
    assert!(scan(&cache, &pool, &meta, &json!({})).await.is_none());
    assert_eq!(hits.load(Relaxed), 0);
    let profile = scan(&cache, &pool, &meta, &json!({"music_sites":["127.0.0.1"]}))
        .await
        .unwrap();
    server.abort();
    assert_eq!(profile.bpm, Some(120));
    assert!(hits.load(Relaxed) >= 2);
}

#[tokio::test]
#[ignore = "Optional timing on a public YouTube URL supplied by the tester."]
async fn time_public_recording() {
    let Ok(url) = std::env::var("CP_PLAYER_MIX_PROBE") else {
        return;
    };
    music::allow(&url, &json!({"music_sites":["youtube.com","youtu.be"]})).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());
    let start = Instant::now();
    let track = music::analysis_track(&url, "")
        .await
        .unwrap_or_else(|_| panic!("lookup failed"));
    let seconds = duration(&track.meta);
    eprintln!(
        "lookup {:?}, HTTP {}, duration {seconds}, bytes {}",
        start.elapsed(),
        track.meta["analysis_http"],
        track.meta["analysis_size"]
    );
    assert!(seconds > 48.);
    let start = Instant::now();
    let profile = remote_profile(
        &cache,
        &ranges::Pool::default(),
        &track.audio,
        "",
        seconds,
        track.meta["analysis_size"].as_u64(),
        false,
    )
    .await;
    eprintln!(
        "parallel ranges and measurement {:?}: {profile:?}",
        start.elapsed()
    );
    let source = Source {
        local: None,
        track: Arc::new(track),
        expected: seconds,
        gain: 0.,
    };
    let start = Instant::now();
    let a = source
        .analysis_window(&cache, 0., 24)
        .await
        .expect("FFmpeg could not read the opening");
    let b = source
        .analysis_window(&cache, seconds - 24., 24)
        .await
        .expect("FFmpeg could not read the ending");
    let reference = measure(&a, Some(&b), false);
    eprintln!(
        "sequential FFmpeg and measurement {:?}: {reference:?}",
        start.elapsed()
    );
    assert!(profile.is_some_and(Profile::valid));
}

#[tokio::test]
#[ignore = "Uses FFmpeg to encode and compare compressed synthetic music."]
async fn compare_native_measurements_to_ffmpeg() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("fixture.wav");
    std::fs::write(&wav, long_song()).unwrap();
    for (ext, codec) in [
        ("m4a", "aac"),
        ("mp4", "aac"),
        ("webm", "libopus"),
        ("mp3", "libmp3lame"),
    ] {
        let path = dir.path().join(format!("song.{ext}"));
        let mut encoder = music::command("ffmpeg");
        encoder
            .args(["-loglevel", "error", "-filter_threads", "1", "-i"])
            .arg(&wav);
        if ext == "mp4" {
            encoder.args([
                "-movflags",
                "empty_moov+default_base_moof+global_sidx",
                "-frag_duration",
                "10000000",
            ]);
        }
        let status = encoder
            .args([
                "-threads", "1", "-ar", "48000", "-ac", "2", "-c:a", codec, "-b:a", "128k",
            ])
            .arg(&path)
            .status()
            .await
            .unwrap();
        assert!(status.success());
        let data = std::fs::read(&path).unwrap();
        let edge = 768 * 1024;
        assert!(data.len() > edge * 2);
        let mut parts = ranges::Parts {
            head: data[..edge].to_vec(),
            tail: data[data.len() - edge..].to_vec(),
            pos: 0,
            len: data.len() as u64,
        };
        let started = Instant::now();
        let compact = segments::compact(&mut parts, 149.);
        assert_eq!(compact.is_some(), ext == "mp4");
        let partial = native::analyze(parts, compact.unwrap_or(149.));
        let elapsed = started.elapsed();
        let full = native::analyze(std::fs::File::open(&path).unwrap(), 149.);
        let read = async |seek: &str| {
            let out = music::command("ffmpeg")
                .args([
                    "-loglevel",
                    "error",
                    "-threads",
                    "1",
                    "-filter_threads",
                    "1",
                    "-ss",
                    seek,
                    "-i",
                ])
                .arg(&path)
                .args([
                    "-t", "24", "-ac", "1", "-ar", "8000", "-f", "s16le", "pipe:1",
                ])
                .output()
                .await
                .unwrap();
            assert!(out.status.success());
            out.stdout
        };
        let started = Instant::now();
        let a = read("0").await;
        let b = read("125").await;
        let reference = measure(&a, Some(&b), false);
        eprintln!(
            "{ext} ranges {partial:?} in {elapsed:?}, local {full:?}, FFmpeg {reference:?} in {:?}",
            started.elapsed()
        );
        for profile in [full.unwrap(), partial.unwrap()] {
            assert_eq!(profile.bpm, reference.bpm);
            assert_eq!(profile.key, reference.key);
            assert!(profile.intro.unwrap().abs_diff(reference.intro.unwrap()) <= 1);
            assert!(profile.outro.unwrap().abs_diff(reference.outro.unwrap()) <= 1);
        }
    }
}
