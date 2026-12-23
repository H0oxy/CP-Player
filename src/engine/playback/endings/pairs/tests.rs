use super::*;

#[tokio::test]
async fn pair_jobs_follow_ordered_neighbors_and_forget_removed_edges() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    let rows = (0..7)
        .map(|i| json!({"url":format!("https://example.test/{i}")}))
        .collect();
    e.lib.add(&pid, rows);
    e.take_next();
    e.paused = false;
    e.s["crossfade_seconds"] = json!(5);
    e.s["prefetch_count"] = json!(5);
    let mut next = e.lookahead();
    e.prepare_pairs(&next);
    assert_eq!(e.endings.1.jobs.len(), 5);
    let ids = |e: &Engine| {
        e.endings
            .1
            .jobs
            .iter()
            .map(|j| j.task.id())
            .collect::<Vec<_>>()
    };
    let old = ids(&e);
    next.swap(0, 1);
    e.prepare_pairs(&next);
    assert_eq!(&ids(&e)[3..], &old[3..]);
    assert!(ids(&e)[..3].iter().all(|id| !old.contains(id)));
    let old = ids(&e);
    next[3].meta["mix_intro"] = json!(3.);
    e.prepare_pairs(&next);
    assert_ne!(ids(&e)[3], old[3]);
    assert_eq!(ids(&e)[4], old[4]);
    next[3].origin = Origin::Test;
    e.prepare_pairs(&next);
    assert_eq!(ids(&e), old[..3]);
    e.s["normalize"] = json!(e.s["normalize"] != true);
    e.prepare_pairs(&next);
    assert!(ids(&e).iter().all(|id| !old.contains(id)));
    e.paused = true;
    e.prepare_pairs(&next);
    assert!(ids(&e).is_empty());
}

fn tone(hz: f32) -> Vec<u8> {
    let count = 8000u32 * 16;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + 2 * count).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(8000u32.to_le_bytes());
    wav.extend(16000u32.to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend((count * 2).to_le_bytes());
    for i in 0..count {
        let phase = std::f32::consts::TAU * hz * (i % 8000) as f32 / 8000.;
        wav.extend(((phase.sin() * 6000.) as i16).to_le_bytes());
    }
    wav
}

#[tokio::test]
#[ignore = "Uses FFmpeg and loopback to verify queue planning without an active network"]
async fn cached_pair_is_ready_offline_and_expires_with_a_file() {
    use axum::{Router, routing::get};
    let files = Router::new()
        .route("/a.wav", get(async || tone(440.)))
        .route("/b.wav", get(async || tone(660.)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap();
    let serving = tokio::spawn(async move { axum::serve(listener, files).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let cache = app.inner.lock().cache.clone();
    let rows = ["a", "b"].map(|id| json!({"url":format!("http://{host}/{id}.wav"),"duration":16}));
    for r in &rows {
        let url = string(r, "url");
        let key = url_key(url);
        let track = music::direct::probe(url, "").await.unwrap();
        cache.fetch(key.clone(), Arc::new(track), 16., false);
        tokio::time::timeout(Duration::from_secs(8), cache.wait_for_file(&key))
            .await
            .unwrap();
    }
    serving.abort();
    {
        let mut e = app.inner.lock();
        let pid = e.lib.active.clone();
        e.lib.add(&pid, rows.to_vec());
        e.take_next();
        e.paused = false;
        e.s["crossfade_seconds"] = json!(5);
        e.s["normalize"] = json!(false);
        let next = e.lookahead();
        e.prepare_pairs(&next[..1]);
    }
    let warm = || {
        app.inner
            .lock()
            .prepared_mix(&rows[0], &rows[1], CueHints::default())
    };
    let ready = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            if let Some(ready) = warm() {
                break ready;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert!(ready.plan.info["seconds"].as_f64().unwrap() > 0.);
    assert_eq!(
        ready.plan.info["waveform"][0].as_array().unwrap().len(),
        640
    );
    let read_side = |r: &Value| cache.file(&url_key(string(r, "url"))).unwrap();
    let (a, t) = read(read_side(&rows[0]), 0., true).await.unwrap();
    let (b, u) = read(read_side(&rows[1]), 0., false).await.unwrap();
    assert_eq!(ready.for_click(&a, &b, t, u).unwrap().info, ready.plan.info);
    assert!(
        app.inner
            .lock()
            .prepared_mix(&rows[1], &rows[0], CueHints::default())
            .is_none()
    );
    // Normalization can finish long after the two files are present.
    // The pair should wake without an unrelated edit or playback event.
    {
        let mut e = app.inner.lock();
        e.s["normalize"] = json!(true);
        let next = e.lookahead();
        e.prepare_pairs(&next[..1]);
    }
    assert!(warm().is_none());
    sleep(Duration::from_millis(1300)).await;
    for r in &rows {
        let key = url_key(string(r, "url"));
        cache.fetch(key, read_side(r).track, 16., true);
    }
    tokio::time::timeout(Duration::from_secs(25), async {
        while warm().is_none() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    cache.invalidate(&url_key(string(&rows[1], "url")));
    assert!(warm().is_none());
}
