//! Run in isolation with CP_PLAYER_AUDIO_SAMPLES=20 for timing, or once for smoke.
use super::*;
use axum::{Router, body::Body, routing::get};
use std::time::Instant;
use tokio::{sync::mpsc, task::JoinHandle};

pub(crate) fn sample_count() -> usize {
    std::env::var("CP_PLAYER_AUDIO_SAMPLES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1)
        .clamp(1, 100)
}

pub(crate) fn report(label: &str, samples: &mut [Duration]) {
    samples.sort_unstable();
    let at = |p: usize| samples[(p * samples.len()).div_ceil(100) - 1].as_secs_f64() * 1000.;
    println!(
        "{label}: n={} p50={:.3} p95={:.3} ms",
        samples.len(),
        at(50),
        at(95)
    );
}

struct Fixture {
    track: Arc<Track>,
    starts: mpsc::UnboundedReceiver<Instant>,
    server: JoinHandle<()>,
}

async fn fixture(kind: &str, seconds: u32, paced: bool) -> Fixture {
    let (codec, mime, packet) = match kind {
        "wav" => ("pcm_s16le", "audio/wav", 4096),
        "mp3" => ("libmp3lame", "audio/mpeg", 512),
        _ => unreachable!(),
    };
    let wave = format!("sine=frequency=440:sample_rate=44100:duration={seconds}");
    let clip = ffmpeg()
        .args([
            "-f", "lavfi", "-i", &wave, "-ac", "2", "-c:a", codec, "-b:a", "128k", "-f", kind,
            "pipe:1",
        ])
        .output()
        .await
        .unwrap();
    assert!(clip.status.success());
    let bytes = axum::body::Bytes::from(clip.stdout);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let track = tests::track(
        format!("http://{}/audio.{kind}", listener.local_addr().unwrap()),
        seconds,
    );
    let (send, starts) = mpsc::unbounded_channel();
    let router = Router::new().route(
        "/{name}",
        get(move || {
            let send = send.clone();
            let bytes = bytes.clone();
            async move {
                send.send(Instant::now()).unwrap();
                let n = bytes.len();
                let start = tokio::time::Instant::now();
                let parts =
                    futures_util::stream::unfold((bytes, 0), move |(bytes, i)| async move {
                        let size = if paced { packet } else { n };
                        let j = i * size;
                        if j >= n {
                            return None;
                        }
                        if paced {
                            tokio::time::sleep_until(start + Duration::from_millis(i as u64 * 20))
                                .await;
                        }
                        Some((
                            Ok::<_, std::io::Error>(bytes.slice(j..(j + size).min(n))),
                            (bytes, i + 1),
                        ))
                    });
                axum::response::Response::builder()
                    .header("content-length", n)
                    .header("content-type", mime)
                    .body(Body::from_stream(parts))
                    .unwrap()
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Fixture {
        track,
        starts,
        server,
    }
}

#[tokio::test]
#[ignore = "Requires FFmpeg. Compares every PCM byte, no output device."]
async fn remote_pcm_latency() {
    let runs = sample_count();
    for kind in ["wav", "mp3"] {
        let Fixture {
            track,
            mut starts,
            server,
        } = fixture(kind, 2, true).await;
        let source = Source {
            track,
            local: None,
            gain: 0.,
            expected: 2.,
        };
        let mut reference = Vec::new();
        for quick in [false, true] {
            let mut times = Vec::new();
            for run in 0..=runs {
                let (mut child, errors, mut pcm) = if quick {
                    let prepared = source.prepare(0.).await.unwrap();
                    (prepared.child, prepared.errors, prepared.bytes)
                } else {
                    let mut child = source.decoder(&source.track.audio, 0., false).unwrap();
                    let errors = tokio::spawn(diagnostics(child.stderr.take().unwrap()));
                    let mut pcm = Vec::with_capacity(16384);
                    child
                        .stdout
                        .as_mut()
                        .unwrap()
                        .read_buf(&mut pcm)
                        .await
                        .unwrap();
                    (child, errors, pcm)
                };
                assert!(pcm.len() >= 4);
                let delay = starts.try_recv().unwrap().elapsed();
                child
                    .stdout
                    .take()
                    .unwrap()
                    .read_to_end(&mut pcm)
                    .await
                    .unwrap();
                assert!(child.wait().await.unwrap().success());
                assert!(errors.await.unwrap().unwrap().is_empty());
                assert!(starts.try_recv().is_err(), "unexpected second request");
                if reference.is_empty() {
                    reference = pcm;
                } else {
                    assert!(pcm == reference, "PCM differs for {kind}");
                }
                if run > 0 {
                    times.push(delay);
                }
            }
            report(&format!("{kind} HTTP to PCM, quick={quick}"), &mut times);
        }
        server.abort();
    }
}

#[tokio::test]
#[ignore = "Requires FFmpeg. Times offline cache startup and seeking without an output device."]
async fn cached_pcm_latency() {
    let runs = sample_count();
    for kind in ["wav", "mp3"] {
        let Fixture {
            track,
            server,
            starts: _starts,
        } = fixture(kind, 180, false).await;
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let (file, expected) = download(&cache, &track, 180.).await.unwrap();
        server.abort();
        let source = Source {
            track,
            local: Some(Arc::new(file)),
            gain: 0.,
            expected,
        };
        for offset in [0., 150.] {
            let mut times = Vec::new();
            for run in 0..=runs {
                let start = Instant::now();
                let mut prepared = source.prepare(offset).await.unwrap();
                let delay = start.elapsed();
                prepared.child.kill().await.ok();
                if run > 0 {
                    times.push(delay);
                }
            }
            report(&format!("cached {kind} to PCM at {offset}s"), &mut times);
        }
    }
}
