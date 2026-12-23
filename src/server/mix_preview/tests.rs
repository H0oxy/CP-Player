use super::*;
use crate::{App, server::command};
use axum::extract::State;

fn setup(dir: &std::path::Path, host: &str) -> (Server, Value) {
    let (app, _) = App::new(dir);
    let req = {
        let mut e = app.inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        let pid = e.lib.active.clone();
        let rows: Vec<_> = (0..3)
            .map(|i| {
                json!({
                    "title":format!("Song {i}"), "url":format!("http://{host}/{i}.wav"),
                    "duration":16, "mix_outro":0, "mix_intro":0,
                })
            })
            .collect();
        let req = json!({
            "cmd":"mix_preview","pid":pid,"instance":e.instance,
            "from":rows[0]["url"],"to":rows[1]["url"],"index":0,"auto":true
        });
        e.lib.add(&pid, rows.clone());
        e.lib.apply_mix(&pid, rows, vec![0, 1, 2], "", false);
        req
    };
    (Server::new(app), req)
}

#[tokio::test]
async fn only_current_adjacent_smart_mix_rows_are_eligible() {
    let dir = tempfile::tempdir().unwrap();
    let (server, request) = setup(dir.path(), "127.0.0.1");
    let reply = command(State(server.clone()), Json(request.clone()))
        .await
        .unwrap()
        .0;
    assert_eq!(reply, json!({"ok":false,"pending":true}));
    let mut wrap = request.clone();
    wrap["index"] = json!(2);
    wrap["from"] = json!("http://127.0.0.1/2.wav");
    wrap["to"] = request["from"].clone();
    assert_eq!(show(&server, &wrap).await.0, reply);
    for (field, invalid) in [
        ("index", json!(u64::MAX)),
        ("index", json!(-1)),
        ("instance", Value::Null),
        ("pid", json!("missing")),
        ("from", json!("http://127.0.0.1/forged.wav")),
        ("to", wrap["from"].clone()),
    ] {
        let mut stale = request.clone();
        stale[field] = invalid;
        let denied = show(&server, &stale).await.0;
        assert_eq!(denied["ok"], false);
        assert!(denied["error"].is_string());
    }
    let mut manual = request.clone();
    manual["auto"] = false.into();
    let _occupied = server.preview_slot.acquire().await.unwrap();
    assert_eq!(show(&server, &manual).await.0["busy"], true);
    server.app.inner.lock().s["blacklist"] = json!([request["to"]]);
    assert!(show(&server, &request).await.0["error"].is_string());
    {
        let mut e = server.app.inner.lock();
        e.s["blacklist"] = json!([]);
        e.harmonic_off(text(&request["pid"]));
    }
    assert!(show(&server, &request).await.0["error"].is_string());
}

fn tone(hz: f32) -> Vec<u8> {
    recording(hz, 16)
}

fn recording(hz: f32, seconds: u32) -> Vec<u8> {
    let frames = 8000u32 * seconds;
    let mut v = b"RIFF".to_vec();
    v.extend((36 + 2 * frames).to_le_bytes());
    v.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    v.extend(8000u32.to_le_bytes());
    v.extend(16000u32.to_le_bytes());
    v.extend(b"\x02\0\x10\0data");
    v.extend((frames * 2).to_le_bytes());
    for i in 0..frames {
        let phase = std::f32::consts::TAU * hz * (i % 8000) as f32 / 8000.;
        v.extend(((phase.sin() * 6000.) as i16).to_le_bytes());
    }
    v
}

#[tokio::test]
#[ignore = "Uses bundled FFmpeg and two synthetic recordings on loopback."]
async fn graphs_are_read_only_and_an_explicit_click_consumes_the_warmed_pair() {
    use axum::{Router, routing::get};
    let files = Router::new()
        .route("/0.wav", get(async || tone(440.)))
        .route("/1.wav", get(async || tone(660.)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (server, mut req) = setup(dir.path(), &listener.local_addr().unwrap().to_string());
    let serving = tokio::spawn(async move { axum::serve(listener, files).await.unwrap() });
    let (cache, rev) = {
        let e = server.app.inner.lock();
        (e.cache.clone(), e.lib.rev)
    };
    req["auto"] = false.into();
    let manual = show(&server, &req).await.0;
    assert_eq!(manual["ok"], true, "{}", manual["error"]);
    assert!(manual.get("audio").is_none());
    assert_eq!(
        manual["preview"]["waveform"][0].as_array().unwrap().len(),
        640
    );
    server.previews.last.lock().take();
    assert!(manual["preview"]["seconds"].as_f64().unwrap() > 0.);
    for field in ["from", "to"] {
        let url = text(&req[field]);
        let key = store::url_key(url);
        let track = music::direct::probe(url, "").await.unwrap();
        cache.fetch(key.clone(), Arc::new(track), 16., false);
        tokio::time::timeout(Duration::from_secs(8), cache.wait_for_file(&key))
            .await
            .unwrap();
    }
    serving.abort();
    req["auto"] = true.into();
    let now = std::time::Instant::now();
    let auto = show(&server, &req).await.0;
    eprintln!("cold graph {:?}", now.elapsed());
    assert_eq!(auto["ok"], true, "{}", auto["error"]);
    assert_eq!(auto["preview"]["seconds"], manual["preview"]["seconds"]);
    {
        let e = server.app.inner.lock();
        assert_eq!(e.lib.rev, rev);
        assert_eq!(e.lib.get(text(&req["pid"])).unwrap().pos, 0);
        assert!(e.queued_keys().is_empty());
    }
    req["cmd"] = "play_transition".into();
    let now = std::time::Instant::now();
    let played = command(State(server.clone()), Json(req.clone()))
        .await
        .unwrap()
        .0;
    eprintln!("warm click {:?}", now.elapsed());
    assert_eq!(played["ok"], true, "{}", played["error"]);
    assert_eq!(played["preview"], auto["preview"]);
    let e = server.app.inner.lock();
    assert_eq!(
        e.current_track(played["eid"].as_u64().unwrap()).unwrap()["url"],
        req["from"]
    );
    assert_eq!(e.lib.get(text(&req["pid"])).unwrap().pos, 1);
    assert!(server.previews.last.lock().is_none());
}

#[tokio::test]
#[ignore = "Muted main output, bundled FFmpeg and loopback recordings"]
async fn auto_on_main_output_hands_off_and_continues_beyond_the_graph() {
    use axum::{Router, routing::get};
    let files = Router::new()
        .route("/0.wav", get(async || tone(440.)))
        .route("/1.wav", get(async || recording(660., 46)))
        .route("/2.wav", get(async || tone(880.)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (server, mut req) = setup(dir.path(), &listener.local_addr().unwrap().to_string());
    let serving = tokio::spawn(async move { axum::serve(listener, files).await.unwrap() });
    req["cmd"] = "play_transition".into();
    req["auto"] = false.into();
    let inner = server.app.inner.clone();
    {
        let mut e = inner.lock();
        e.s["volume_self"] = json!(0.);
        e.s["volume_stream"] = json!(0.);
        e.s["crossfade_seconds"] = json!(0);
        e.s["switch_fade_ms"] = json!(0);
        let pid = text(&req["pid"]);
        let mut rows = e.lib.get(pid).unwrap().tracks.to_vec();
        rows[1]["duration"] = json!(46);
        e.lib.apply_mix(pid, rows, vec![0, 1, 2], "", false);
        e.command(&json!({"cmd":"pl_play","id":pid,"index":2}));
    }
    let worker = tokio::spawn(crate::engine::run(inner.clone()));
    tokio::time::timeout(Duration::from_secs(8), async {
        while inner.lock().snapshot()["now"]["playing"] != true {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap();
    let now = std::time::Instant::now();
    let result = show(&server, &req).await.0;
    assert_eq!(result["ok"], true, "{}", result["error"]);
    let mut heard_a = false;
    let mut heard_b = false;
    let mut after = false;
    let mut heard_c = false;
    while now.elapsed() < Duration::from_secs(65) {
        let state = inner.lock().snapshot();
        let track = &state["now"];
        let elapsed = track["elapsed"].as_f64().unwrap_or_default();
        if track["playing"] == true {
            if track["url"] == req["from"] && !heard_a {
                heard_a = true;
                eprintln!("cold click to A {:?}, source {elapsed:.3}s", now.elapsed());
                assert!(elapsed > 5.);
                tokio::time::sleep(Duration::from_millis(300)).await;
                inner.lock().command(&json!({"cmd":"pause"}));
                let at = inner.lock().snapshot()["now"]["elapsed"].clone();
                tokio::time::sleep(Duration::from_millis(180)).await;
                assert_eq!(inner.lock().snapshot()["now"]["elapsed"], at);
                inner.lock().command(&json!({"cmd":"pause"}));
            }
            if track["url"] == req["to"] {
                if !heard_b {
                    eprintln!("A -> B {:?}, source {elapsed:.3}s", now.elapsed());
                    assert_eq!(state["transition_rev"], 1);
                    heard_b = true;
                }
                after |= elapsed > 42.;
            }
            if text(&track["url"]).ends_with("/2.wav") {
                eprintln!("B -> C {:?}", now.elapsed());
                heard_c = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    worker.abort();
    serving.abort();
    assert!(
        heard_a && heard_b && after && heard_c,
        "A={heard_a} B={heard_b} after={after} C={heard_c}"
    );
}

#[tokio::test]
async fn superseded_click_cannot_replace_a_newer_selection() {
    let dir = tempfile::tempdir().unwrap();
    let (server, mut req) = setup(dir.path(), "127.0.0.1");
    req["cmd"] = "play_transition".into();
    let hold = server.previews.manual.acquire().await.unwrap();
    let inner = server.app.inner.clone();
    let copy = server.clone();
    let run = tokio::spawn(async move { show(&copy, &req).await.0 });
    tokio::task::yield_now().await;
    assert_eq!(inner.lock().snapshot()["paused"], true);
    inner.lock().command(&json!({"cmd":"pl_play","index":2}));
    server.previews.clicks.send_replace(());
    drop(hold);
    assert_eq!(run.await.unwrap()["ok"], false);
    assert!(text(&inner.lock().snapshot()["now"]["url"]).ends_with("/2.wav"));
}
