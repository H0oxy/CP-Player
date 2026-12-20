use super::*;
use std::fs;

#[test]
fn failed_history_is_recovered_before_twitch_can_issue_a_refund() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let (app, _) = App::new(dir.path());
    fs::create_dir(&path).unwrap();
    {
        let mut e = app.inner.lock();
        enqueue(&mut e, 1);
        e.take_next();
        e.current.as_mut().unwrap().heard = 30.;
        e.finish(true);
        assert!(e.history_dirty && dir.path().join("history.pending.json").is_file());
    }
    drop(app);
    let (reboot, _) = App::new(dir.path());
    let mut e = reboot.inner.lock();
    assert_eq!(e.pending_answers(), [("1".to_string(), true)]);
    fs::remove_dir(&path).unwrap();
    e.retry_history();
    assert!(!e.history_dirty && !dir.path().join("history.pending.json").exists());
    assert_eq!(
        App::new(dir.path()).0.inner.lock().pending_answers(),
        e.pending_answers()
    );

    fs::write(&path, "{broken").unwrap();
    let (broken, _) = App::new(dir.path());
    assert!(!broken.inner.lock().history_available());
    broken.inner.lock().retry_history();
    assert_eq!(fs::read_to_string(&path).unwrap(), "{broken");
    fs::write(&path, "[]").unwrap();
    assert!(broken.inner.lock().history_available());
}

#[test]
fn stale_actions_and_stale_drop_targets_are_harmless() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    let a = enqueue(&mut e, 1);
    let b = enqueue(&mut e, 2);
    let c = enqueue(&mut e, 3);
    let d = enqueue(&mut e, 4);
    e.take_next();
    for cmd in ["ban", "skip", "pause", "seek", "back", "like"] {
        let result = e.command(&json!({"cmd":cmd,"eid":b,"t":33})).unwrap();
        assert!(result["error"].is_string());
    }
    assert!(e.s["blacklist"].as_array().unwrap().is_empty());
    assert_eq!(e.current.as_ref().unwrap().id, a);
    assert!(!e.paused && replies.try_recv().is_err());
    let err = e
        .command(&json!({"cmd":"q_move","eid":b,"target":a,"after":true,"to":2}))
        .unwrap();
    assert!(err["error"].is_string());
    e.command(&json!({"cmd":"q_move","eid":b,"target":c,"after":true}));
    assert_eq!(e.orders.iter().map(|o| o.id).collect::<Vec<_>>(), [c, b, d]);
    let pid = e.lib.active.clone();
    e.lib.add(&pid, (1..=4).map(track).collect());
    e.lib.remove(&pid, string(&track(2), "url"));
    e.command(
        &json!({"cmd":"pl_move","url":track(1)["url"],"target":track(3)["url"],"after":true}),
    );
    assert_eq!(
        e.lib.get(&pid).unwrap().tracks.as_slice(),
        [track(3), track(1), track(4)]
    );
}

#[test]
fn interrupted_order_keeps_position_and_seek_to_end_is_not_a_full_play() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    let first = enqueue(&mut e, 1);
    let second = enqueue(&mut e, 2);
    e.take_next();
    e.position = 41.5;
    e.current.as_mut().unwrap().gain = Some(0.);
    e.play_now(second);
    e.current.as_mut().unwrap().heard = 30.;
    e.finish(true);
    e.take_next();
    assert_eq!(e.elapsed(), 41.5);
    assert_eq!(e.current.as_ref().unwrap().id, first);
    assert_eq!(e.current.as_ref().unwrap().heard, 0.);
    e.command(&json!({"cmd":"seek","eid":first,"t":179.5}));
    e.current.as_mut().unwrap().heard = 0.5;
    assert_eq!(e.current.as_ref().unwrap().gain, Some(0.));
    e.finish(true);
    assert_eq!(replies.try_recv().unwrap(), ("2".into(), true));
    assert_eq!(replies.try_recv().unwrap(), ("1".into(), false));
}

#[tokio::test]
async fn completed_orders_count_only_audio_sent_to_the_stream() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    for (n, duration, mirror_every, expected) in [(1, 31, 100, false), (2, 2, 1, true)] {
        let playback = {
            let mut e = app.inner.lock();
            enqueue(&mut e, n);
            e.take_next();
            e.current.as_mut().unwrap().meta["duration"] = json!(duration);
            e.meter()
        };
        playback.test_mirror(duration, mirror_every).await;
        assert_eq!(playback.played(), duration as f64);
        assert_eq!(playback.heard(), if n == 1 { 7.75 } else { 2. });
        app.inner.lock().finish(true);
        assert_eq!(replies.try_recv().unwrap(), (n.to_string(), expected));
    }
    // A restart must not hide a gap in the previous stream output.
    let before = {
        let mut e = app.inner.lock();
        enqueue(&mut e, 3);
        e.take_next();
        e.current.as_mut().unwrap().meta["duration"] = json!(2.);
        e.meter()
    };
    before.test_mirror(1, 100).await;
    let after = {
        let mut e = app.inner.lock();
        e.command(&json!({"cmd":"pause"}));
        e.command(&json!({"cmd":"pause"}));
        e.meter()
    };
    after.test_mirror(1, 1).await;
    app.inner.lock().finish(true);
    assert_eq!(replies.try_recv().unwrap(), ("3".into(), false));
    assert!(replies.try_recv().is_err());
}

#[test]
fn failure_streak_is_local_to_a_playlist() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let a = e.lib.active.clone();
    e.lib.add(&a, (1..=3).map(track).collect());
    for _ in 0..2 {
        e.take_next();
        e.failed("network");
    }
    let b = e.lib.create("Other", true, "");
    e.lib.add(&b, vec![track(4), track(5)]);
    e.take_next();
    e.failed("network");
    assert!(!e.paused);
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().meta, track(5));
}

#[test]
fn final_policy_uses_new_limits_and_both_urls() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    let text = string(&track(1), "url").to_string();
    for (n, (field, value)) in [
        ("music_sites", json!(["youtube.com"])),
        ("music_min_views", json!(42)),
        ("music_max_minutes", json!(1)),
        ("blacklist", json!([text])),
        ("blacklist", json!([track(2)["url"]])),
    ]
    .into_iter()
    .enumerate()
    {
        let id = n.to_string();
        e.s["music_sites"] = json!(["example.com"]);
        e.received(&id, "viewer", &text);
        let old = e.s[field].take();
        e.s[field] = value;
        e.commit_order(id.clone(), text.clone(), Ok((track(2), None)));
        e.s[field] = old;
        assert!(e.orders.is_empty());
        assert_eq!(replies.try_recv().unwrap(), (id, false));
    }
}

pub(super) fn local(e: &mut Engine, origin: Origin, url: String) -> Entry {
    let entry = e.entry(
        origin,
        json!({"title":"audio","url":url,"duration":3.}),
        String::new(),
    );
    let t = Track {
        initial: None,
        secondary: None,
        checked: Instant::now(),
        meta: entry.meta.clone(),
        site: "localhost".into(),
        audio: Stream {
            url,
            headers: String::new(),
        },
        video: None,
        proxy: String::new(),
    };
    assert!(entry.ready.set(Ok(Arc::new(t))).is_ok());
    entry
}

#[test]
fn switching_proxy_invalidates_signed_streams() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let entry = local(
        &mut e,
        Origin::Order("o".into()),
        "https://example.com/song".into(),
    );
    e.orders.push_back(entry);
    e.s["music_proxy"] = json!("http://127.0.0.1:8001");
    e.refresh_route();
    assert!(e.orders[0].track().is_none());
}

#[tokio::test]
async fn failed_priority_order_leaves_the_background_and_next_order_intact() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let generation;
    let id;
    {
        let mut e = app.inner.lock();
        e.s["orders_first"] = json!(true);
        let pid = e.lib.active.clone();
        e.lib.add(&pid, vec![track(1)]);
        e.take_next();
        generation = e.generation;
        id = enqueue(&mut e, 2);
        enqueue(&mut e, 3);
        assert!(
            e.orders[0]
                .ready
                .set(Err(music::Unavailable("blocked".into())))
                .is_ok()
        );
    }
    prepare_head(&app.inner, generation, id).await;
    let e = app.inner.lock();
    assert_eq!(e.generation, generation);
    assert_eq!(e.current.as_ref().unwrap().meta, track(1));
    assert_eq!(e.orders[0].meta, track(3));
    assert_eq!(replies.try_recv().unwrap(), ("2".into(), false));
}

#[tokio::test]
async fn tighter_limits_refund_a_queued_priority_order_before_interrupting_the_playlist() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let (generation, id) = {
        let mut e = app.inner.lock();
        e.s["orders_first"] = json!(true);
        e.s["music_sites"] = json!(["127.0.0.1"]);
        let pid = e.lib.active.clone();
        e.lib.add(&pid, vec![track(1)]);
        e.take_next();
        let url = "http://127.0.0.1:9/song.wav";
        let song = local(&mut e, Origin::Replay, url.into());
        e.received("one", "viewer", url);
        e.commit_order(
            "one".into(),
            url.into(),
            Ok((song.meta.clone(), song.track().cloned())),
        );
        e.s["music_min_likes"] = json!(1);
        (e.generation, e.orders[0].id)
    };
    timeout(
        Duration::from_secs(2),
        prepare_head(&app.inner, generation, id),
    )
    .await
    .unwrap();
    let e = app.inner.lock();
    assert_eq!(e.generation, generation);
    assert_eq!(e.current.as_ref().unwrap().meta, track(1));
    assert!(e.orders.is_empty());
    assert!(string(e.log.back().unwrap(), "reason").contains("лайков"));
    assert_eq!(replies.try_recv().unwrap(), ("one".into(), false));
    assert!(replies.try_recv().is_err());
}

#[tokio::test]
#[ignore = "Uses real FFmpeg, loopback and muted audio"]
async fn immediate_orders_wait_for_first_pcm_and_do_not_overtake() {
    use axum::{Router, routing::get};
    let dir = tempfile::tempdir().unwrap();
    let (app, _rx) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hit = Arc::new(Notify::new());
    // Keep the gate open for subsequent HTTP Range reads of the same WAV.
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let (ready, send) = (hit.clone(), release.clone());
    let routes = Router::new()
        .route(
            "/one.wav",
            get(move |headers| {
                let (ready, send) = (ready.clone(), send.clone());
                async move {
                    ready.notify_one();
                    drop(send.acquire().await.unwrap());
                    full(headers).await
                }
            }),
        )
        .route("/{name}", get(full));
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let (background, first) = {
        let mut e = app.inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        e.s["orders_first"] = json!(true);
        e.s["volume_self"] = json!(0.);
        e.s["normalize"] = json!(false);
        let pid = e.lib.active.clone();
        let bg = local(
            &mut e,
            Origin::Playlist(pid.clone()),
            format!("{base}/bg.wav"),
        );
        let one = local(
            &mut e,
            Origin::Order("one".into()),
            format!("{base}/one.wav"),
        );
        let two = local(
            &mut e,
            Origin::Order("two".into()),
            format!("{base}/two.wav"),
        );
        let ids = (bg.id, one.id);
        e.lib.add(&pid, vec![bg.meta.clone()]);
        e.select_entry(bg, 0.);
        e.command(&json!({"cmd":"pause"}));
        e.orders.extend([one, two]);
        assert!(e.immediate().is_none() && e.paused);
        e.command(&json!({"cmd":"pause"}));
        ids
    };
    let worker = tokio::spawn(run(app.inner.clone()));
    timeout(Duration::from_secs(3), hit.notified())
        .await
        .unwrap();
    let wait = async |id| {
        timeout(Duration::from_secs(2), async {
            loop {
                let snapshot = app.inner.lock().snapshot();
                if snapshot["now"]["playing"] == true && snapshot["now"]["eid"] == id {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("waiting for {id}, current {}", app.inner.lock().snapshot()))
    };
    wait(background).await;
    assert_eq!(app.inner.lock().orders[0].id, first);
    release.add_permits(1);
    wait(first).await;
    let e = app.inner.lock();
    assert!(e.immediate().is_none() && e.orders.len() == 1 && e.resume.is_some());
    worker.abort();
    server.abort();
}
