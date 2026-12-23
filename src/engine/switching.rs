//! Callback boundaries on muted Windows outputs. Run in isolation for timings.
use super::*;
use axum::{Router, routing::get};
use std::sync::atomic::{AtomicUsize, Ordering};

async fn live(inner: &Shared, url: &str) -> Playback {
    timeout(Duration::from_secs(8), async {
        loop {
            {
                let e = inner.lock();
                if e.current.as_ref().is_some_and(|c| c.url() == url) && e.playback.played() > 0. {
                    return e.playback.clone();
                }
            }
            sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("waiting for {url}, state {}", inner.lock().snapshot()))
}

#[tokio::test]
#[ignore = "Two loopback WAV streams, FFmpeg and muted Windows audio"]
async fn crossfade_reuses_the_output_counts_the_intro_and_survives_pause() {
    let seconds = std::env::var("CP_PLAYER_CROSSFADE_SECONDS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1)
        .clamp(1, crate::audio::crossfade::MAX_SECONDS);
    check_overlap(seconds, true, QueueSetup::Ready).await;
}

#[tokio::test]
#[ignore = "Checks ordinary switching on muted Windows outputs"]
async fn crossfade_plain_keeps_the_short_intro_and_skips_tempo_analysis() {
    check_overlap(5, false, QueueSetup::Ready).await;
}

#[tokio::test]
#[ignore = "Verifies a late duration, 8.6 s runout and 0.8 s intro on muted Windows outputs"]
async fn crossfade_before_quiet_end_with_unknown_initial_duration() {
    for smart in [false, true] {
        check_overlap(8, smart, QueueSetup::QuietEnd).await;
    }
}

#[tokio::test]
#[ignore = "Checks an incoming track with no duration and a stalled full download on muted outputs"]
async fn crossfade_can_use_a_decoded_intro_before_the_incoming_duration_is_known() {
    for smart in [false, true] {
        check_overlap(8, smart, QueueSetup::UnknownNext).await;
    }
}

#[tokio::test]
#[ignore = "Checks both saved marks and natural EOF without an overlap on muted Windows audio"]
async fn crossfade_honors_confirmed_marks_even_when_the_old_track_is_too_short() {
    check_overlap(8, true, QueueSetup::Marked).await;
    check_overlap(3, true, QueueSetup::NoOverlap).await;
}

#[tokio::test]
#[ignore = "Changes the queue during playback on muted Windows outputs"]
async fn crossfade_replans_after_late_arrival_and_reorder() {
    check_overlap(3, true, QueueSetup::Late).await;
    check_overlap(3, false, QueueSetup::Reorder).await;
}

#[derive(PartialEq)]
enum QueueSetup {
    Ready,
    Late,
    Reorder,
    QuietEnd,
    UnknownNext,
    Marked,
    NoOverlap,
}

async fn check_overlap(seconds: u32, smart: bool, setup: QueueSetup) {
    let duration = seconds * 3;
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let a = format!("{base}/a.wav");
    let b = format!("{base}/b.wav");
    let unknown = setup == QueueSetup::UnknownNext;
    let quiet = unknown || matches!(setup, QueueSetup::QuietEnd | QueueSetup::Marked);
    let marked = unknown || matches!(setup, QueueSetup::Marked | QueueSetup::NoOverlap);
    let short = setup == QueueSetup::NoOverlap;
    let length = move |incoming: bool| if short && !incoming { 1 } else { duration };
    let routes = Router::new().route(
        "/{name}",
        get(
            move |axum::extract::Path(name): axum::extract::Path<String>,
                  headers: axum::http::HeaderMap| async move {
                let channel = usize::from(name == "b.wav");
                let mut bytes = wav(44100 * length(channel == 1));
                for (i, pair) in bytes[44..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let intro = if marked {
                        242550
                    } else if quiet {
                        35280
                    } else {
                        8820
                    };
                    let low = channel == 1 && i < intro
                        || quiet && channel == 0 && i >= 44100 * duration as usize - 379260;
                    if low && !marked {
                        continue;
                    }
                    // Above the digital silence gate. Only the marked
                    // fixtures have a confirmed low-level lead-in.
                    let amplitude = if low { 550. } else { 8500. };
                    let phase =
                        i as f64 * std::f64::consts::TAU * if channel == 0 { 440. } else { 880. }
                            / 44100.;
                    pair[channel * 2..channel * 2 + 2]
                        .copy_from_slice(&((phase.sin() * amplitude) as i16).to_le_bytes());
                }
                if unknown && channel == 1 {
                    use futures_util::{StreamExt, stream};
                    // The decoder has the lead-in and over 16 seconds of
                    // music, but the independent cache cannot finish yet.
                    bytes.truncate(44 + 44100 * 4 * 22);
                    let body = stream::once(async { Ok::<_, std::io::Error>(bytes) })
                        .chain(stream::pending());
                    return axum::response::Response::builder()
                        .header("Content-Type", "audio/wav")
                        .body(axum::body::Body::from_stream(body))
                        .unwrap();
                }
                wav_response(headers, &bytes)
            },
        ),
    );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let late = {
        let mut e = app.inner.lock();
        e.s["volume_self"] = json!(0.);
        e.s["volume_stream"] = json!(0.);
        e.s["crossfade_seconds"] = json!(if smart { seconds } else { 0 });
        e.s["switch_fade_ms"] = json!(seconds.min(5) * 1000);
        e.s["normalize"] = json!(seconds > 1 && !marked);
        e.s["device_stream"] = json!(crate::audio::devices()[0]);
        let local = |e: &mut Engine, url: String| {
            let duration = if unknown && url == b {
                0
            } else {
                length(url != a)
            };
            let mut item = regression::local(e, Origin::Manual, url);
            item.meta["duration"] = json!(duration);
            let ready = Arc::get_mut(&mut item.ready).unwrap().get_mut().unwrap();
            Arc::get_mut(ready.as_mut().unwrap()).unwrap().meta["duration"] = json!(duration);
            item
        };
        let mut old = local(&mut e, a.clone());
        if quiet {
            old.meta["mix_outro"] = json!(8.6);
        }
        if setup == QueueSetup::QuietEnd {
            old.meta["duration"] = json!(0);
            let ready = Arc::get_mut(&mut old.ready).unwrap().get_mut().unwrap();
            Arc::get_mut(ready.as_mut().unwrap()).unwrap().meta["duration"] = json!(0);
        }
        let mut new = local(&mut e, b.clone());
        if marked {
            new.meta["mix_intro"] = json!(5.5);
        }
        e.select_entry(old, 0.);
        if setup == QueueSetup::Reorder {
            let other = local(&mut e, format!("{base}/c.wav"));
            e.orders.push_back(other);
        }
        if setup == QueueSetup::Late {
            Some(new)
        } else {
            e.orders.push_back(new);
            None
        }
    };
    let worker = tokio::spawn(run(app.inner.clone()));
    let before = live(&app.inner, &a).await;
    if short {
        let after = live(&app.inner, &b).await;
        assert!(!after.crossfade_active());
        let start = app.inner.lock().position;
        assert!(
            (start - 5.46).abs() < 0.011,
            "natural EOF started at {start}"
        );
        timeout(Duration::from_secs(6), async {
            while app.inner.lock().current.is_some() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!((after.played() + start - f64::from(duration)).abs() < 0.04);
        assert_eq!(app.inner.lock().previous.len(), 2);
        worker.abort();
        server.abort();
        return;
    }
    if matches!(setup, QueueSetup::Late | QueueSetup::Reorder) {
        sleep(Duration::from_millis(1200)).await;
        let mut e = app.inner.lock();
        assert!(e.draining);
        if setup == QueueSetup::Reorder {
            e.orders.swap(0, 1);
        } else {
            e.orders.push_back(late.unwrap());
        }
        e.wake();
    }
    // Steady tones with no pulse or dynamics use the five-second blend.
    let expected = seconds.min(5);
    let wait = duration - expected - 2 - if quiet { 8 } else { 0 };
    sleep(Duration::from_secs(u64::from(wait))).await;
    if quiet {
        assert!((app.inner.lock().current.as_ref().unwrap().duration() - 24.).abs() < 0.05);
    }
    let after = live(&app.inner, &b).await;
    sleep(Duration::from_millis(330)).await;
    let overlap = {
        let e = app.inner.lock();
        assert_eq!(e.snapshot()["transition_rev"], 1);
        assert_eq!(e.transition_preview()["rev"], 1);
        e.last_mix["seconds"].as_f64().expect("expected overlap")
    };
    let interval = after
        .callback_times(false)
        .0
        .duration_since(before.callback_times(false).1);
    println!("Actual overlap {overlap:.4} s. Last old to first new callback {interval:?}");
    assert!((overlap - f64::from(expected)).abs() < 0.13);
    let cut = if quiet {
        let e = app.inner.lock();
        let cut = e.last_mix["outro"].as_f64().unwrap();
        println!(
            "smart={smart}, join={:.3}, cut={cut:.3}, intro={:.3}",
            before.played(),
            e.position
        );
        let (expected_cut, expected_intro) = if marked { (8.44, 5.46) } else { (8.56, 0.76) };
        assert!((cut - expected_cut).abs() < 0.011);
        assert!((e.position - expected_intro).abs() < 0.011);
        assert_eq!(e.last_mix["intro"].as_f64(), Some(e.position));
        if unknown {
            assert!(e.cache.file(&url_key(&b)).is_none());
            assert_eq!(e.current.as_ref().unwrap().duration(), 0.);
            assert!(e.position + 3. * overlap <= 22.);
        }
        cut
    } else {
        0.
    };
    assert!((before.played() + overlap + cut - f64::from(duration)).abs() < 0.01);
    assert!(interval < Duration::from_millis(100));
    if setup != QueueSetup::Ready {
        assert!(after.crossfade_active());
        assert_eq!(
            app.inner.lock().orders.len(),
            usize::from(setup == QueueSetup::Reorder)
        );
        worker.abort();
        server.abort();
        return;
    }
    let paused = {
        let mut e = app.inner.lock();
        if smart {
            assert!((e.position - 0.16).abs() < 0.011);
        } else {
            assert_eq!(e.position, 0.);
            assert_eq!(e.last_mix["simple"], true);
            assert!(e.last_mix.get("bpm_in").is_none());
        }
        assert!(e.playback.crossfade_active());
        assert!(e.orders.is_empty());
        e.command(&json!({"cmd":"pause"}));
        e.position
    };
    sleep(Duration::from_millis(160)).await;
    {
        let mut e = app.inner.lock();
        assert!(e.paused);
        assert_eq!(e.elapsed(), paused);
        e.command(&json!({"cmd":"pause"}));
    }
    let resumed = live(&app.inner, &b).await;
    assert!(resumed.crossfade_active());
    timeout(Duration::from_secs(u64::from(duration) + 3), async {
        while app.inner.lock().current.is_some() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!((paused + resumed.played() - f64::from(duration)).abs() < 0.04);
    assert_eq!(resumed.inserted_silence(), 0);
    assert_eq!(app.inner.lock().previous.len(), 2);
    assert!(replies.try_recv().is_err());
    worker.abort();
    server.abort();
}

#[tokio::test]
#[ignore = "Transition timing with FFmpeg, loopback and muted Windows audio"]
async fn switch_latency() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let hits = requests.clone();
    let routes = Router::new()
        .route(
            "/slow/{name}",
            get(move |headers: axum::http::HeaderMap| {
                let initial = headers.get("range").is_none_or(|h| h == "bytes=0-");
                let first = initial && hits.fetch_add(1, Ordering::SeqCst) == 0;
                async move {
                    // Cache download is still busy. The playback connection
                    // needs 220 ms for the first response. Do not count
                    // subsequent seeks past the WAV header as new decoders.
                    if initial {
                        sleep(Duration::from_millis(if first { 4000 } else { 220 })).await;
                    }
                    full(headers).await
                }
            }),
        )
        .route("/cold/{name}", get(full))
        .route(
            "/{name}",
            get(async || ([("content-type", "audio/wav")], wav(44100 * 3 / 5))),
        );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let dual = std::env::var_os("CP_PLAYER_SWITCH_DUAL").is_some();
    let (cache, pid) = {
        let mut e = app.inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        e.s["normalize"] = json!(false);
        e.s["volume_self"] = json!(0.);
        e.s["volume_stream"] = json!(0.);
        e.s["orders_first"] = json!(true);
        if dual {
            e.s["device_stream"] = json!(crate::audio::devices()[0]);
        }
        (e.cache.clone(), e.lib.active.clone())
    };
    let urls = [format!("{base}/a.wav"), format!("{base}/b.wav")];
    let mut tracks = Vec::new();
    for url in &urls {
        let meta = json!({"title":"local","url":url,"duration":0.6,"repeatable":true});
        let track = Arc::new(Track {
            initial: None,
            secondary: None,
            checked: Instant::now(),
            meta: meta.clone(),
            site: "localhost".into(),
            audio: Stream {
                url: url.clone(),
                headers: String::new(),
            },
            video: None,
            proxy: String::new(),
        });
        cache.fetch(url_key(url), track, 0.6, false);
        tracks.push(meta);
    }
    timeout(Duration::from_secs(5), async {
        while urls.iter().any(|u| cache.file(&url_key(u)).is_none()) {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    app.inner.lock().lib.add(&pid, tracks.clone());
    let runs = std::env::var("CP_PLAYER_SWITCH_SAMPLES")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 24);
    let mut seq = 0;
    for label in [
        "playlist-next",
        "playlist-skip",
        "order-next",
        "order-skip",
        "order-delayed-next",
        "priority-cached",
        "priority-new",
    ] {
        let mut commands = Vec::new();
        let mut intervals = Vec::new();
        let mut mirrors = Vec::new();
        for n in 0..runs {
            seq += 1;
            let order_first = label.starts_with("order");
            let priority = label.starts_with("priority");
            let natural = label.ends_with("next");
            let delayed = label == "order-delayed-next";
            let target = if delayed {
                requests.store(0, Ordering::SeqCst);
                format!("{base}/slow/{n}.wav")
            } else if label == "priority-new" {
                format!("{base}/cold/{n}.wav")
            } else {
                urls[1].clone()
            };
            {
                let mut e = app.inner.lock();
                e.cancel_orders();
                e.lib.set_pos(&pid, 0);
                if order_first {
                    let one = e.entry(
                        Origin::Order(format!("head-{seq}")),
                        tracks[0].clone(),
                        "first".into(),
                    );
                    e.orders.push_back(one);
                }
            }
            let worker = tokio::spawn(run(app.inner.clone()));
            let before = live(&app.inner, &urls[0]).await;
            if delayed {
                let mut e = app.inner.lock();
                let item =
                    regression::local(&mut e, Origin::Order(format!("next-{seq}")), target.clone());
                e.orders.push_back(item);
                e.wake();
            } else if order_first {
                order(
                    app.inner.clone(),
                    format!("next-{seq}"),
                    "viewer".into(),
                    target.clone(),
                )
                .await;
            }
            sleep(Duration::from_millis(160)).await;
            let start = Instant::now();
            if priority {
                order(
                    app.inner.clone(),
                    format!("incoming-{seq}"),
                    "viewer".into(),
                    target.clone(),
                )
                .await;
            } else if !natural {
                app.inner.lock().command(&json!({"cmd":"skip"}));
            }
            let after = live(&app.inner, &target).await;
            sleep(Duration::from_millis(65)).await;
            let (first, _) = after.callback_times(false);
            if delayed {
                assert_eq!(requests.load(Ordering::SeqCst), 2);
            }
            if !natural {
                commands.push(first.duration_since(start).as_secs_f64() * 1000.);
            }
            intervals.push(
                first
                    .duration_since(before.callback_times(false).1)
                    .as_secs_f64()
                    * 1000.,
            );
            if dual {
                mirrors.push(
                    after
                        .callback_times(true)
                        .0
                        .duration_since(before.callback_times(true).1)
                        .as_secs_f64()
                        * 1000.,
                );
            }
            if natural {
                assert!((before.played() - 0.6).abs() < 0.001);
                if dual && order_first {
                    assert_eq!(before.heard(), before.played());
                }
            }
            if order_first {
                assert_eq!(
                    replies.try_recv().unwrap(),
                    (format!("head-{seq}"), natural)
                );
            }
            worker.abort();
            let _ = worker.await;
            let mut e = app.inner.lock();
            e.cancel_orders();
            e.finish(false);
            e.resume = None;
            while replies.try_recv().is_ok() {}
        }
        if !commands.is_empty() {
            latency::report(&format!("{label} action"), &mut commands);
        }
        latency::report(&format!("{label} interval"), &mut intervals);
        if dual {
            latency::report(&format!("{label} mirror"), &mut mirrors);
        }
    }
    server.abort();
}

#[tokio::test]
#[ignore = "Uses FFmpeg and loopback HTTP. No sound device needed."]
async fn simultaneous_orders_share_one_probe_and_keep_separate_answers() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut answers) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/same.wav", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let routes = Router::new().route(
        "/same.wav",
        get(move |headers| {
            count.fetch_add(1, Ordering::SeqCst);
            full(headers)
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    {
        let mut e = app.inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        e.received("one", "a", &url);
        e.received("two", "b", &url);
    }
    let (a, b) = tokio::join!(
        validate(app.inner.clone(), "one".into(), url.clone()),
        validate(app.inner.clone(), "two".into(), url.clone())
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(Arc::ptr_eq(a.1.as_ref().unwrap(), b.1.as_ref().unwrap()));
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    let source = Source {
        track: a.1.as_ref().unwrap().clone(),
        local: None,
        gain: 0.,
        expected: 3.,
    };
    let _ready = source.prepare(0.).await.unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert!(source.track.initial.as_ref().unwrap().take().is_none());
    server.abort();
    let mut e = app.inner.lock();
    e.commit_order("one".into(), url.clone(), Ok(a));
    e.s["blacklist"] = json!([url]);
    e.commit_order("two".into(), url, Ok(b));
    assert_eq!(e.orders.len(), 1);
    assert_eq!(answers.try_recv().unwrap(), ("two".into(), false));
    e.take_next();
    e.current.as_mut().unwrap().heard = 3.;
    e.finish(true);
    assert_eq!(answers.try_recv().unwrap(), ("one".into(), true));
    assert!(answers.try_recv().is_err());
}

// A complete file is not necessarily ready after the first few hundred milliseconds.
// Keep the HTTP delay out of the interval between consecutive device callbacks.
#[tokio::test]
#[ignore = "Slow loopback source and muted Windows output"]
async fn manual_handoff_latency() {
    let count = std::env::var("CP_PLAYER_SWITCH_SAMPLES")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 12);
    for (mode, delay) in [
        ("skip", 480),
        ("skip", 80),
        ("play_now", 80),
        ("pl_play", 80),
    ] {
        let mut actions = Vec::new();
        let mut gaps = Vec::new();
        for _ in 0..count {
            let dir = tempfile::tempdir().unwrap();
            let (app, _) = App::new(dir.path());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let a = format!("{base}/a.wav");
            let b = format!("{base}/b.wav");
            let requests = AtomicUsize::new(0);
            let hits = Arc::new(requests);
            let routes = Router::new().route("/a.wav", get(full)).route(
                "/b.wav",
                get(move |headers: axum::http::HeaderMap| {
                    let first = hits.fetch_add(1, Ordering::SeqCst) == 0;
                    async move {
                        if headers.get("range").is_none_or(|h| h == "bytes=0-") {
                            sleep(Duration::from_millis(if first { 4000 } else { 220 })).await;
                        }
                        full(headers).await
                    }
                }),
            );
            let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
            let cmd = {
                let mut e = app.inner.lock();
                e.s["volume_self"] = json!(0.);
                e.s["orders_first"] = json!(false);
                e.s["normalize"] = json!(false);
                let pid = e.lib.active.clone();
                let song = regression::local(&mut e, Origin::Playlist(pid.clone()), a.clone());
                let next = regression::local(&mut e, Origin::Manual, b.clone());
                e.lib.add(&pid, vec![song.meta.clone()]);
                e.select_entry(song, 0.);
                let id = next.id;
                if mode == "pl_play" {
                    let mut next = next;
                    next.origin = Origin::Playlist(pid.clone());
                    e.lib.add(&pid, vec![next.meta.clone()]);
                    e.upcoming.push(Preload {
                        item: next.clone(),
                        task: tokio::spawn(async {}),
                        promoted: tokio::sync::watch::channel(false).0,
                    });
                    e.cache
                        .fetch(next.key(), next.track().unwrap().clone(), 3., false);
                } else {
                    e.orders.push_back(next);
                }
                json!({"cmd":mode,"id":pid,"url":b,"eid": if mode=="skip" {e.current.as_ref().unwrap().id} else {id}})
            };
            let worker = tokio::spawn(run(app.inner.clone()));
            let before = live(&app.inner, &a).await;
            sleep(Duration::from_millis(delay)).await;
            let position = before.played();
            let start = Instant::now();
            assert_eq!(app.inner.lock().command(&cmd), Some(json!({})));
            let after = live(&app.inner, &b).await;
            let first = after.callback_times(false).0;
            if first.duration_since(start) > Duration::from_millis(150) {
                assert!(
                    before.played() > position + 0.05,
                    "old output stopped while waiting for {mode}"
                );
            }
            actions.push(first.duration_since(start).as_secs_f64() * 1000.);
            gaps.push(
                first
                    .duration_since(before.callback_times(false).1)
                    .as_secs_f64()
                    * 1000.,
            );
            worker.abort();
            let _ = worker.await;
            app.inner.lock().cache.retain_jobs(&HashSet::new());
            server.abort();
        }
        latency::report(&format!("{mode}-{delay} action"), &mut actions);
        latency::report(&format!("{mode}-{delay} interval"), &mut gaps);
    }
}

// The first stream can already be warm while all five full-file transfers
// are unfinished. Exercise actual Next commands against the same engine.
#[tokio::test]
#[ignore = "Requires FFmpeg and muted Windows output"]
async fn burst_handoffs() {
    let count = std::env::var("CP_PLAYER_SWITCH_SAMPLES")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 12);
    // Distinct audio fingerprints catch a stale decoder even if the UI and
    // queue report the correct URL. The meter reads PCM before muting.
    let tones = Arc::new([86., 323., 992., 3000., 9022.].map(|hz| {
        let mut data = wav(44100 * 3);
        for (i, frame) in data[44..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let v = (12000. * (std::f32::consts::TAU * hz * i as f32 / 44100.).sin()) as i16;
            frame[..2].copy_from_slice(&v.to_le_bytes());
        }
        data
    }));
    for slow in [true, false] {
        let mut actions = Vec::new();
        let mut intervals = Vec::new();
        for _ in 0..count {
            let dir = tempfile::tempdir().unwrap();
            let (app, _) = App::new(dir.path());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let urls: Vec<_> = (0..=5).map(|i| format!("{base}/{i}.wav")).collect();
            let opens = Arc::new(AtomicUsize::new(0));
            let started = opens.clone();
            let tracks = tones.clone();
            let routes = Router::new().route("/0.wav", get(full)).route(
                "/{name}",
                get(
                    move |axum::extract::Path(name): axum::extract::Path<String>,
                          headers: axum::http::HeaderMap| {
                        let tracks = tracks.clone();
                        let index =
                            name.strip_suffix(".wav").unwrap().parse::<usize>().unwrap() - 1;
                        if !headers.contains_key("range") {
                            started.fetch_add(1, Ordering::SeqCst);
                        }
                        async move {
                            if slow {
                                // FFmpeg asks for a range when copying to disk. The
                                // sequential WAV decoder needs only the stream start.
                                let copy = headers.contains_key("range");
                                sleep(Duration::from_millis(if copy { 4000 } else { 220 })).await;
                            }
                            wav_response(headers, &tracks[index])
                        }
                    },
                ),
            );
            let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
            {
                let mut e = app.inner.lock();
                e.s["volume_self"] = json!(0.);
                e.s["volume_stream"] = json!(0.);
                e.s["normalize"] = json!(false);
                let song = regression::local(&mut e, Origin::Replay, urls[0].clone());
                e.select_entry(song, 0.);
                for url in &urls[1..] {
                    let next = regression::local(&mut e, Origin::Manual, url.clone());
                    e.orders.push_back(next);
                }
            }
            let worker = tokio::spawn(run(app.inner.clone()));
            let mut before = live(&app.inner, &urls[0]).await;
            sleep(Duration::from_millis(700)).await;
            if slow {
                // Check the lookahead itself, independent of OS callback timing.
                timeout(Duration::from_secs(2), async {
                    while opens.load(Ordering::SeqCst) < 5 {
                        sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("all five streams should open before the first click");
            }
            sleep(Duration::from_millis(65)).await;
            for (i, url) in urls[1..].iter().enumerate() {
                let start = Instant::now();
                {
                    let mut e = app.inner.lock();
                    let eid = e.current.as_ref().unwrap().id;
                    assert_eq!(e.command(&json!({"cmd":"skip","eid":eid})), Some(json!({})));
                }
                let after = live(&app.inner, url).await;
                assert!(
                    !after.crossfade_active(),
                    "manual Next must cut immediately"
                );
                assert!(!after.has_attack(), "manual Next must start at full gain");
                let first = after.callback_times(false).0;
                let action = first.duration_since(start).as_secs_f64() * 1000.;
                actions.push(action);
                intervals.push(
                    first
                        .duration_since(before.callback_times(false).1)
                        .as_secs_f64()
                        * 1000.,
                );
                sleep(Duration::from_millis(65)).await;
                let spectrum = after.levels();
                assert_eq!(spectrum.len(), 7);
                assert!(
                    spectrum[i] > -24. && spectrum[6] < -90.,
                    "wrong audio for {url}: {spectrum:?}"
                );
                assert_eq!(app.inner.lock().orders.len(), 4 - i);
                if slow {
                    assert_eq!(opens.load(Ordering::SeqCst), 5, "a stream opened twice");
                }
                before = after;
            }
            worker.abort();
            let _ = worker.await;
            app.inner.lock().cache.retain_jobs(&HashSet::new());
            server.abort();
        }
        let label = if slow { "stream" } else { "cached" };
        latency::report(&format!("burst-{label} action"), &mut actions);
        latency::report(&format!("burst-{label} interval"), &mut intervals);
    }
}

#[tokio::test]
#[ignore = "Requires FFmpeg and muted Windows output"]
async fn finished_download_replaces_a_stalled_open() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/late.wav", listener.local_addr().unwrap());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(Notify::new());
    let gate = release.clone();
    let router = Router::new().route(
        "/late.wav",
        get(move |headers: axum::http::HeaderMap| {
            let gate = gate.clone();
            let tx = tx.clone();
            async move {
                if headers.contains_key("range") {
                    if headers["range"] == "bytes=0-" {
                        gate.notified().await;
                    }
                } else {
                    let _ = tx.send(());
                    std::future::pending::<()>().await;
                }
                full(headers).await
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let cache = {
        let mut e = app.inner.lock();
        e.s["volume_self"] = json!(0.);
        e.s["volume_stream"] = json!(0.);
        e.s["normalize"] = json!(false);
        let item = regression::local(&mut e, Origin::Manual, url.clone());
        e.cache
            .fetch(item.key(), item.track().unwrap().clone(), 3., false);
        e.select_entry(item, 0.);
        e.cache.clone()
    };
    let worker = tokio::spawn(run(app.inner.clone()));
    timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let start = Instant::now();
    release.notify_one();
    let result = timeout(Duration::from_secs(2), live(&app.inner, &url)).await;
    worker.abort();
    let _ = worker.await;
    server.abort();
    assert!(cache.file(&url_key(&url)).is_some());
    assert!(
        result.is_ok(),
        "completed cache entry was ignored while the decoder waited"
    );
    println!("late copy to first callback {:?}", start.elapsed());
}

#[tokio::test]
#[ignore = "Requires FFmpeg and loopback HTTP"]
async fn stalled_youtube_order_starts_its_own_backup() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/stall.wav", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let opens = requests.clone();
    let router = Router::new().route(
        "/stall.wav",
        get(move |headers: axum::http::HeaderMap| {
            let first = opens.fetch_add(1, Ordering::SeqCst) == 0;
            async move {
                if first {
                    sleep(Duration::from_secs(4)).await;
                }
                full(headers).await
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let page = "https://www.youtube.com/watch?v=abcdefghijk";
    let (generation, id) = {
        let mut e = app.inner.lock();
        e.s["music_sites"] = json!(["youtube.com"]);
        e.s["normalize"] = json!(false);
        e.s["orders_first"] = json!(true);
        let pid = e.lib.active.clone();
        e.lib.add(&pid, vec![track(1)]);
        e.take_next();
        let mut item = regression::local(&mut e, Origin::Order("new".into()), page.into());
        let ready = Arc::get_mut(&mut item.ready).unwrap().get_mut().unwrap();
        let resolved = Arc::get_mut(ready.as_mut().unwrap()).unwrap();
        resolved.audio.url = url;
        resolved.site = "youtube.com".into();
        let id = item.id;
        e.orders.push_back(item);
        (e.generation, id)
    };
    let start = Instant::now();
    timeout(
        Duration::from_secs(6),
        prepare_head(&app.inner, generation, id),
    )
    .await
    .unwrap();
    server.abort();
    let e = app.inner.lock();
    println!("cold order to prepared audio {:?}", start.elapsed());
    assert!(e.prepared.is_some());
    assert_eq!(e.current.as_ref().unwrap().id, id);
    assert!(e.cache.file(&url_key(page)).is_some());
    assert!(replies.try_recv().is_err() && e.log.is_empty());
}

#[tokio::test]
#[ignore = "Requires FFmpeg and muted Windows output"]
async fn pending_priority_order_survives_fast_next_and_returns_to_playlist() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let urls = ["a", "b", "c", "d"].map(|name| format!("{base}/{name}.wav"));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let gate = release.clone();
    let routes = Router::new()
        .route(
            "/b.wav",
            get(move |headers: axum::http::HeaderMap| {
                let gate = gate.clone();
                if !headers.contains_key("range") {
                    let _ = tx.send(());
                }
                async move {
                    drop(gate.acquire().await.unwrap());
                    full(headers).await
                }
            }),
        )
        .route("/{name}", get(full));
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    {
        let mut e = app.inner.lock();
        e.s["volume_self"] = json!(0.);
        e.s["volume_stream"] = json!(0.);
        e.s["music_sites"] = json!(["127.0.0.1"]);
        e.s["orders_first"] = json!(true);
        e.s["normalize"] = json!(false);
        let pid = e.lib.active.clone();
        let song = regression::local(&mut e, Origin::Playlist(pid.clone()), urls[0].clone());
        let next = regression::local(&mut e, Origin::Playlist(pid.clone()), urls[3].clone());
        e.lib.add(&pid, vec![song.meta.clone(), next.meta.clone()]);
        e.select_entry(song, 0.);
        e.cache
            .fetch(next.key(), next.track().unwrap().clone(), 3., false);
    }
    let worker = tokio::spawn(run(app.inner.clone()));
    let before = live(&app.inner, &urls[0]).await;
    let (a, b, c) = {
        let mut e = app.inner.lock();
        let one = regression::local(&mut e, Origin::Order("one".into()), urls[1].clone());
        let two = regression::local(&mut e, Origin::Order("two".into()), urls[2].clone());
        let ids = (e.current.as_ref().unwrap().id, one.id, two.id);
        e.orders.extend([one, two]);
        e.wake();
        ids
    };
    timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let skip = |id| {
        assert_eq!(
            app.inner.lock().command(&json!({"cmd":"skip","eid":id})),
            Some(json!({}))
        );
    };
    skip(a);
    {
        let e = app.inner.lock();
        assert_eq!(e.target(), Some(b), "a click replaced the active decoder");
        assert_eq!(e.snapshot()["pending"]["eid"], b);
    }
    let pos = before.played();
    sleep(Duration::from_millis(90)).await;
    assert!(before.played() > pos);
    assert!(rx.try_recv().is_err(), "duplicate HTTP request");
    skip(a);
    live(&app.inner, &urls[2]).await;
    {
        let e = app.inner.lock();
        assert_eq!(e.current.as_ref().unwrap().id, c);
        assert_eq!(e.orders[0].id, b);
        assert!(e.log.is_empty() && replies.try_recv().is_err());
    }
    skip(c);
    release.add_permits(1);
    live(&app.inner, &urls[1]).await;
    assert_eq!(replies.try_recv().unwrap(), ("two".into(), false));
    skip(b);
    live(&app.inner, &urls[3]).await;
    assert_eq!(replies.try_recv().unwrap(), ("one".into(), false));
    assert!(replies.try_recv().is_err());
    assert_eq!(
        app.inner.lock().history()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    worker.abort();
    let _ = worker.await;
    server.abort();
}

#[tokio::test]
#[ignore = "Requires FFmpeg and muted Windows output"]
async fn an_order_opening_at_the_end_of_a_song_keeps_its_connection() {
    for cancel in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (a, b) = (format!("{base}/a.wav"), format!("{base}/b.wav"));
        let opens = Arc::new(AtomicUsize::new(0));
        let started = opens.clone();
        let routes = Router::new().route("/a.wav", get(full)).route(
            "/b.wav",
            get(move |headers: axum::http::HeaderMap| {
                let copy = headers.contains_key("range");
                if !copy {
                    started.fetch_add(1, Ordering::SeqCst);
                }
                async move {
                    if !copy {
                        if cancel {
                            std::future::pending::<()>().await;
                        }
                        sleep(Duration::from_millis(800)).await;
                    }
                    full(headers).await
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        {
            let mut e = app.inner.lock();
            e.s["volume_self"] = json!(0.);
            e.s["volume_stream"] = json!(0.);
            e.s["music_sites"] = json!(["127.0.0.1"]);
            e.s["orders_first"] = json!(true);
            let song = regression::local(&mut e, Origin::Replay, a.clone());
            e.select_entry(song, 2.4);
        }
        let worker = tokio::spawn(run(app.inner.clone()));
        let before = live(&app.inner, &a).await;
        let start = Instant::now();
        {
            let mut e = app.inner.lock();
            let one = regression::local(&mut e, Origin::Order("one".into()), b.clone());
            e.orders.push_back(one);
            e.wake();
        }
        if cancel {
            // Wait for the previous song to end without letting the order
            // through. Cancelling it must also drop its blocked preparation.
            timeout(Duration::from_secs(2), async {
                while !app
                    .inner
                    .lock()
                    .current
                    .as_ref()
                    .is_some_and(|e| e.url() == b)
                {
                    sleep(Duration::from_millis(4)).await;
                }
            })
            .await
            .unwrap();
            {
                let mut e = app.inner.lock();
                assert_eq!(e.playback.heard(), 0.);
                let next = regression::local(&mut e, Origin::Manual, a.clone());
                e.orders.push_back(next);
                e.external_status("one", false);
            }
            timeout(Duration::from_secs(2), live(&app.inner, &a))
                .await
                .unwrap();
            let e = app.inner.lock();
            assert_eq!(e.history()["items"][0]["status"], "refund");
            assert!(e.prepared.is_none());
        } else {
            let after = live(&app.inner, &b).await;
            println!(
                "overlap elapsed {:?}, interval {:?}",
                after.callback_times(false).0.duration_since(start),
                after
                    .callback_times(false)
                    .0
                    .duration_since(before.callback_times(false).1)
            );
        }
        worker.abort();
        let _ = worker.await;
        server.abort();
        assert_eq!(
            opens.load(Ordering::SeqCst),
            1,
            "old track ending restarted the next one"
        );
    }
}

// Start with catalogue entries only. Exercise both the resolver and the
// independent, duration-checked file download for all five lookahead slots.
#[tokio::test]
#[ignore = "Real FFmpeg and delayed loopback transfers"]
async fn five_cold_copies() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let peak = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let high = peak.clone();
    let routes = Router::new().route(
        "/{name}",
        get(move |headers: axum::http::HeaderMap| {
            let (active, high) = (active.clone(), high.clone());
            async move {
                match headers.get("range") {
                    None => sleep(Duration::from_millis(160)).await,
                    Some(r) if r == "bytes=0-" => {
                        high.fetch_max(active.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                        sleep(Duration::from_millis(450)).await;
                        active.fetch_sub(1, Ordering::SeqCst);
                    }
                    _ => {}
                }
                full(headers).await
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let urls: Vec<_> = (0..5).map(|i| format!("{base}/{i}.wav")).collect();
    let start = Instant::now();
    let cache = {
        let mut e = app.inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        e.s["normalize"] = json!(false);
        e.s["prefetch_count"] = json!(5);
        let pid = e.lib.active.clone();
        let tracks = urls
            .iter()
            .map(|u| json!({"title":u,"url":u,"duration":3}))
            .collect();
        e.lib.add(&pid, tracks);
        e.prefetch_next();
        e.cache.clone()
    };
    timeout(Duration::from_secs(10), async {
        for url in &urls {
            cache.wait_for_file(&url_key(url)).await;
        }
    })
    .await
    .unwrap();
    server.abort();
    let peak = peak.load(Ordering::SeqCst);
    println!(
        "prefetch-five ready={} ms concurrent={peak}",
        start.elapsed().as_millis()
    );
    assert!(peak >= 4, "expected overlapping transfers, got {peak}");
    // Measure the five silent copies after the origin has gone offline.
    {
        let mut e = app.inner.lock();
        let current = e.entry(
            Origin::Manual,
            json!({"url":"https://example.test/current"}),
            String::new(),
        );
        e.select_entry(current, 0.);
        let next = e.lookahead();
        e.prepare_endings(&next);
    }
    timeout(Duration::from_secs(8), async {
        while !urls
            .iter()
            .all(|url| app.inner.lock().endings.seconds(&url_key(url)) >= 2.98)
        {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

// Both a premature EOF and a connection that stops sending bytes must
// let an independent copy take over while the initial audio is queued.
#[tokio::test]
#[ignore = "Requires FFmpeg, loopback and muted Windows audio"]
async fn backup_before_buffer_runs_out() {
    check_backup(false).await;
    check_backup(true).await;
}

async fn check_backup(stall: bool) {
    use futures_util::{StreamExt, stream};

    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/repair.wav", listener.local_addr().unwrap());
    let routes = Router::new().route(
        "/repair.wav",
        get(move |headers: axum::http::HeaderMap| async move {
            if headers.contains_key("range") {
                sleep(Duration::from_millis(75)).await;
                full(headers).await
            } else if stall {
                let mut head = wav(44100 * 3);
                head.truncate(44 + 44100 * 5);
                let body =
                    stream::once(async { Ok::<_, std::io::Error>(head) }).chain(stream::pending());
                axum::response::Response::builder()
                    .header("Content-Type", "audio/wav")
                    .body(axum::body::Body::from_stream(body))
                    .unwrap()
            } else {
                wav_response(headers, &wav(44100 * 5 / 4))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let (generation, first) = {
        let mut e = app.inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        e.s["volume_self"] = json!(0.);
        e.s["volume_stream"] = json!(0.);
        let item = regression::local(&mut e, Origin::Order("resume".into()), url);
        e.select_entry(item, 0.);
        (e.generation, e.playback.clone())
    };
    timeout(Duration::from_secs(8), play_current(&app.inner, generation))
        .await
        .unwrap();
    server.abort();
    let e = app.inner.lock();
    println!(
        "stall={stall} sessions={} playback={:.6} s, inserted silence={} frames",
        e.session,
        first.played(),
        first.inserted_silence()
    );
    assert_eq!(replies.try_recv().unwrap(), ("resume".into(), true));
    assert!(replies.try_recv().is_err());
    assert_eq!(e.log.len(), 1);
    assert_eq!(e.session, 1);
    assert_eq!(first.inserted_silence(), 0);
    assert!((first.played() - 3.).abs() <= 0.001);
    assert!(!e.snapshot()["notices"].to_string().contains("прервался"));
}

#[tokio::test]
#[ignore = "Requires FFmpeg and loopback HTTP"]
async fn cache_recovers_a_transient_download_without_retrying_permanent_errors() {
    use axum::{http::StatusCode, response::IntoResponse};
    let dir = tempfile::tempdir().unwrap();
    let (app, _replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let failed = Arc::new(AtomicUsize::new(0));
    let refused = Arc::new(AtomicUsize::new(0));
    let short = Arc::new(AtomicUsize::new(0));
    let (a, b, c) = (failed.clone(), refused.clone(), short.clone());
    let routes = Router::new()
        .route(
            "/retry.wav",
            get(move |headers| {
                let first = a.fetch_add(1, Ordering::SeqCst) == 0;
                async move {
                    if first {
                        StatusCode::SERVICE_UNAVAILABLE.into_response()
                    } else {
                        full(headers).await
                    }
                }
            }),
        )
        .route(
            "/short.wav",
            get(move |headers| {
                let first = c.fetch_add(1, Ordering::SeqCst) == 0;
                async move {
                    if first {
                        wav_response(headers, &wav(44100 * 5 / 4))
                    } else {
                        full(headers).await
                    }
                }
            }),
        )
        .route(
            "/blocked.wav",
            get(move || {
                b.fetch_add(1, Ordering::SeqCst);
                async { StatusCode::FORBIDDEN }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let cache = app.inner.lock().cache.clone();
    for file in ["retry", "blocked", "short"] {
        let url = format!("{base}/{file}.wav");
        let song = regression::local(&mut app.inner.lock(), Origin::Manual, url);
        cache.fetch(song.key(), song.track().unwrap().clone(), 3., false);
    }
    for file in ["retry", "short"] {
        let copy = timeout(
            Duration::from_secs(6),
            cache.wait_for_file(&url_key(&format!("{base}/{file}.wav"))),
        )
        .await
        .unwrap();
        assert!((copy.seconds - 3.).abs() < 0.01);
    }
    assert!(short.load(Ordering::SeqCst) >= 2);
    assert!(failed.load(Ordering::SeqCst) >= 2);
    assert_eq!(refused.load(Ordering::SeqCst), 1);
    assert!(
        cache
            .file(&url_key(&format!("{base}/blocked.wav")))
            .is_none()
    );
    server.abort();
}

#[tokio::test]
#[ignore = "Requires FFmpeg and loopback HTTP"]
async fn temporary_outage_does_not_consume_a_pending_priority_order() {
    use axum::{http::StatusCode, response::IntoResponse};
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/order.wav", listener.local_addr().unwrap());
    let attempts = Arc::new(AtomicUsize::new(0));
    let count = attempts.clone();
    let routes = Router::new().route(
        "/order.wav",
        get(move |headers| {
            let n = count.fetch_add(1, Ordering::SeqCst);
            async move {
                if n < 3 {
                    StatusCode::SERVICE_UNAVAILABLE.into_response()
                } else {
                    full(headers).await
                }
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let (generation, id) = {
        let mut e = app.inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        e.s["orders_first"] = json!(true);
        let pid = e.lib.active.clone();
        e.lib.add(&pid, vec![track(1)]);
        e.take_next();
        let mut order = regression::local(&mut e, Origin::Order("resume".into()), url);
        let ready = Arc::get_mut(&mut order.ready).unwrap().get_mut().unwrap();
        Arc::get_mut(ready.as_mut().unwrap()).unwrap().meta["direct_format"] = json!("wav");
        let id = order.id;
        e.orders.push_back(order);
        (e.generation, id)
    };
    let pending = prepare_head(&app.inner, generation, id);
    tokio::pin!(pending);
    let restored = async {
        while app.inner.lock().notices.is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
        let e = app.inner.lock();
        let item = &e.orders[0];
        e.cache
            .fetch(item.key(), item.track().unwrap().clone(), 3., false);
    };
    tokio::select! {
        _ = &mut pending => panic!("a temporary error consumed the order"),
        result = timeout(Duration::from_secs(10), restored) => result.unwrap(),
    }
    // A verified copy is ready before the 2 s network retry. Use it now.
    timeout(Duration::from_secs(1), &mut pending).await.unwrap();
    server.abort();
    let e = app.inner.lock();
    assert!(e.prepared.is_some());
    assert!(
        e.cache
            .file(&e.current.as_ref().unwrap().audio_key())
            .is_some()
    );
    assert!(attempts.load(Ordering::SeqCst) >= 4);
    assert_eq!(e.current.as_ref().unwrap().id, id);
    assert!(replies.try_recv().is_err() && e.log.is_empty());
    assert_eq!(e.notices.len(), 1);
}
