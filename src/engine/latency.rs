// Run alone so the global extraction pool and audio clock are uncontended.
use super::*;
use axum::{Router, routing::get};
use std::time::Instant;

pub(super) fn report(label: &str, samples: &mut [f64]) {
    samples.sort_by(f64::total_cmp);
    let at = |p: usize| samples[(p * samples.len()).div_ceil(100) - 1];
    println!(
        "{label} n={} p50={:.3} p95={:.3} ms {samples:.2?}",
        samples.len(),
        at(50),
        at(95)
    );
}

#[tokio::test]
#[ignore = "Local latency measurement, requires yt-dlp, FFmpeg and muted Windows audio"]
async fn order_latency() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = App::new(dir.path());
    {
        let mut e = app.inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        e.s["music_max_minutes"] = json!(0);
        e.s["normalize"] = json!(false);
        e.s["volume_self"] = json!(0.);
        e.s["volume_stream"] = json!(0.);
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (started, mut ready) = tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(Notify::new());
    let barrier = release.clone();
    let routes = Router::new()
        .route(
            "/slow.wav",
            get(move |headers| {
                let started = started.clone();
                let barrier = barrier.clone();
                async move {
                    let _ = started.send(());
                    let _ = timeout(Duration::from_secs(5), barrier.notified()).await;
                    full(headers).await
                }
            }),
        )
        .route("/{name}", get(full));
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let worker = tokio::spawn(run(app.inner.clone()));
    let mut next = 0;
    let runs = std::env::var("CP_PLAYER_ORDER_SAMPLES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 12);
    for label in ["direct", "repeat", "catalogue", "loaded"] {
        let mut accepted = Vec::new();
        let mut audible = Vec::new();
        for n in 0..runs {
            // A query string deliberately keeps the two catalogue scenarios
            // on the generic yt-dlp path even if the payload is a WAV.
            let suffix = if matches!(label, "catalogue" | "loaded") {
                "?v=1"
            } else {
                ""
            };
            let url = format!("{base}/{label}{n}.wav{suffix}").replace("repeat", "direct");
            let mut background = Vec::new();
            if label == "loaded" {
                while ready.try_recv().is_ok() {}
                for _ in 0..3 {
                    let slow = format!("{base}/slow.wav");
                    background.push(tokio::spawn(async move { music::meta(&slow, "").await }));
                }
                for _ in 0..2 {
                    timeout(Duration::from_secs(10), ready.recv())
                        .await
                        .unwrap()
                        .unwrap();
                }
                // Give a third worker time to enter HTTP if it has a permit.
                let third = timeout(Duration::from_millis(300), ready.recv()).await;
                println!(
                    "HTTP backlog before order: {}",
                    if third.is_ok() { 3 } else { 2 }
                );
                let release = release.clone();
                tokio::spawn(async move {
                    sleep(Duration::from_millis(1600)).await;
                    release.notify_waiters();
                });
            }
            next += 1;
            let start = Instant::now();
            order(
                app.inner.clone(),
                next.to_string(),
                "fixture".into(),
                url.clone(),
            )
            .await;
            accepted.push(start.elapsed().as_secs_f64() * 1000.);
            let eid = app.inner.lock().added["id"].as_u64().unwrap();
            timeout(Duration::from_secs(12), async {
                loop {
                    {
                        let e = app.inner.lock();
                        if e.current.as_ref().is_some_and(|c| c.id == eid)
                            && e.playback.played() > 0.
                        {
                            break;
                        }
                    }
                    sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .unwrap();
            audible.push(start.elapsed().as_secs_f64() * 1000.);
            timeout(Duration::from_secs(5), async {
                while app.inner.lock().cache.file(&url_key(&url)).is_none() {
                    sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            app.inner.lock().command(&json!({"cmd":"skip","eid":eid}));
            if !background.is_empty() {
                sleep(Duration::from_millis(1700).saturating_sub(start.elapsed())).await;
                for job in background {
                    job.abort();
                    let _ = job.await;
                }
            }
        }
        report(&format!("{label} accepted"), &mut accepted);
        report(&format!("{label} output"), &mut audible);
    }
    worker.abort();
    server.abort();
}

#[tokio::test]
#[ignore = "Loopback HTTP timing, compares real state polling with event delivery"]
async fn widget_latency() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    app.inner.lock().s["port"] = json!(addr.port());
    let router = crate::server::router(app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut events = client
        .get(format!("http://{addr}/api/orders"))
        .send()
        .await
        .unwrap();
    let push = events.status().is_success();
    let mut times = Vec::new();
    for i in 1..=20 {
        let state = || client.get(format!("http://{addr}/api/state")).send();
        let _ = state().await.unwrap().bytes().await.unwrap();
        let poll = tokio::time::Instant::now() + Duration::from_millis(300);
        sleep(Duration::from_millis((i * 137) % 300)).await;
        let start = Instant::now();
        {
            let mut e = app.inner.lock();
            e.added = json!({"id":i,"status":"accepted","title":"Synthetic"});
            let added = e.added.clone();
            e.events.send(added);
        }
        if push {
            let mut data = String::new();
            timeout(Duration::from_secs(2), async {
                while !data.contains(&format!("\"id\":{i},")) {
                    data.push_str(&String::from_utf8_lossy(
                        &events.chunk().await.unwrap().unwrap(),
                    ));
                }
            })
            .await
            .unwrap();
        } else {
            tokio::time::sleep_until(poll).await;
            let value: Value = state().await.unwrap().json().await.unwrap();
            assert_eq!(value["added"]["id"], i);
        }
        times.push(start.elapsed().as_secs_f64() * 1000.);
    }
    report(if push { "SSE" } else { "poll" }, &mut times);
    server.abort();
}
