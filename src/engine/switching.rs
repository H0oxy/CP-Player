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
            server.abort();
            let _ = worker.await;
        }
        latency::report(&format!("{mode}-{delay} action"), &mut actions);
        latency::report(&format!("{mode}-{delay} interval"), &mut gaps);
    }
}
