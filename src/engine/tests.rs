use super::*;
use crate::{App, music::Stream};
use tokio::time::timeout;

fn track(n: u8) -> Value {
    json!({"title":format!("Song {n}"),"url":format!("https://example.com/song/{n}"),"duration":180})
}

fn enqueue(e: &mut Engine, n: u8) -> u64 {
    let item = e.entry(Origin::Order(n.to_string()), track(n), "viewer".into());
    let id = item.id;
    e.orders.insert(e.personal_start(), item);
    id
}

#[test]
fn poster_preserves_slots_priority_and_privacy_without_advancing() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    e.s["orders_first"] = json!(false);
    let pid = e.lib.active.clone();
    let mut song = track(2);
    song["thumbnail"] = json!("https://example.com/song.jpg");
    e.lib.add(&pid, vec![track(1), song, track(3)]);
    e.take_next();
    assert!(e.widget_snapshot().get("poster_cards").is_none());
    e.s["widget_theme"] = json!("poster");
    let empty = json!({"thumbnail":"","request":false});
    let next = json!({"thumbnail":"https://example.com/song.jpg","request":false});
    assert_eq!(e.widget_snapshot()["poster_cards"], json!([next, empty]));
    enqueue(&mut e, 4);
    e.orders[0].origin = Origin::Manual;
    e.orders[0].meta["thumbnail"] = json!("file:///private");
    let order = enqueue(&mut e, 5);
    e.orders[0].meta["thumbnail"] = json!("https://example.com/request.jpg");
    let requested = json!({"thumbnail":"https://example.com/request.jpg","request":true});
    assert_eq!(e.snapshot()["poster_cards"], json!([requested, empty]));
    e.s["orders_first"] = json!(true);
    assert_eq!(
        e.widget_snapshot()["poster_cards"],
        json!([requested, empty])
    );
    assert_eq!(e.orders[0].id, order);
    assert_eq!(e.lib.peek().unwrap().1, 1);
}

#[test]
fn lookahead_follows_orders_and_playlist_edits_without_consuming_them() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, (1..=4).map(track).collect());
    e.take_next();
    let titles = |e: &mut Engine| {
        e.lookahead()
            .iter()
            .map(|t| t.meta["title"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(titles(&mut e), ["Song 2", "Song 3", "Song 4", "Song 1"]);
    e.s["prefetch_count"] = json!(3);
    e.command(&json!({"cmd":"pl_move","url":track(4)["url"],"to":1}));
    assert_eq!(titles(&mut e), ["Song 4", "Song 2", "Song 3"]);
    let a = enqueue(&mut e, 5);
    assert_eq!(titles(&mut e), ["Song 5", "Song 4", "Song 2"]);
    let b = enqueue(&mut e, 6);
    let c = enqueue(&mut e, 7);
    e.command(&json!({"cmd":"q_move","eid":c,"to":0}));
    assert_eq!(titles(&mut e), ["Song 7", "Song 5", "Song 6"]);
    e.command(&json!({"cmd":"remove","eid":a}));
    assert_eq!(titles(&mut e), ["Song 7", "Song 6", "Song 4"]);
    e.position = 42.;
    e.play_now(c);
    assert_eq!(titles(&mut e), ["Song 6", "Song 1", "Song 4"]);
    e.finish(true);
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().id, b);
    assert_eq!(titles(&mut e), ["Song 1", "Song 4", "Song 2"]);
    e.finish(true);
    e.take_next();
    assert_eq!(e.position, 41.);
    assert_eq!(e.current.as_ref().unwrap().meta["title"], "Song 1");
    let other = e.lib.create("Other", true, "");
    e.lib.add(&other, vec![track(8), track(9)]);
    e.lib.set_pos(&other, 1);
    assert_eq!(titles(&mut e), [json!("Song 9"), json!("Song 8")]);
    assert_eq!(e.lib.peek().unwrap().1, 1);
}

#[tokio::test]
async fn second_click_releases_the_previous_priority_slot_without_consuming_the_order() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, vec![track(1)]);
    e.take_next();
    let first = enqueue(&mut e, 2);
    let second = enqueue(&mut e, 3);
    e.s["orders_first"] = json!(false);
    for item in e.orders.clone() {
        e.upcoming.push(Preload {
            item,
            task: tokio::spawn(std::future::pending()),
            promoted: tokio::sync::watch::channel(false).0,
        });
    }
    assert!(e.skip_live());
    e.prefetch_next();
    assert!(*e.upcoming[0].promoted.borrow());
    assert!(e.skip_live());
    e.prefetch_next();
    assert_eq!(e.upcoming.len(), 1);
    assert_eq!(e.upcoming[0].item.id, second);
    assert!(*e.upcoming[0].promoted.borrow());
    assert_eq!(e.orders[0].id, first);
    assert_eq!(e.orders.len(), 2);
}

#[tokio::test]
async fn priority_request_promotes_its_lookup_and_cancels_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let (mut head, mut other) = {
        let mut e = app.inner.lock();
        let pid = e.lib.active.clone();
        e.lib.add(&pid, vec![track(1)]);
        e.take_next();
        e.s["orders_first"] = json!(true);
        let head_id = enqueue(&mut e, 2);
        e.orders[0].meta["thumbnail"] = json!("https://example.com/cover.jpg");
        enqueue(&mut e, 3);
        let mut job = |i: usize| {
            let (promoted, rx) = tokio::sync::watch::channel(false);
            let item = e.orders[i].clone();
            e.upcoming.push(Preload {
                item,
                task: tokio::spawn(std::future::pending()),
                promoted,
            });
            rx
        };
        let head = job(0);
        let other = job(1);
        e.prefetch_next();
        assert_eq!(e.upcoming.len(), 1);
        assert_eq!(e.upcoming[0].item.id, head_id);
        assert_eq!(
            e.widget_snapshot()["cover_preload"],
            json!(["https://example.com/cover.jpg"])
        );
        assert_eq!(e.current.as_ref().unwrap().meta, track(1));
        e.upcoming.pop().unwrap().task.abort();
        (head, other)
    };
    head.changed().await.unwrap();
    assert!(*head.borrow());
    assert!(other.changed().await.is_err());
}

#[tokio::test]
async fn unavailable_preload_refunds_once_and_does_not_skip_the_next_order() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let generation = {
        let mut e = app.inner.lock();
        enqueue(&mut e, 1);
        enqueue(&mut e, 2);
        let item = e.orders.front().unwrap();
        assert!(
            item.ready
                .set(Err(music::Unavailable("WMG".into())))
                .is_ok()
        );
        e.take_next();
        e.generation
    };
    play_current(&app.inner, generation).await;
    assert_eq!(replies.try_recv().unwrap(), ("1".into(), false));
    assert!(replies.try_recv().is_err());
    let mut e = app.inner.lock();
    assert!(e.log[0]["reason"].as_str().unwrap().contains("WMG"));
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().meta["title"], "Song 2");
}

#[test]
fn extended_network_retries_respect_manual_pause_and_skip() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    let first = enqueue(&mut e, 1);
    let next = enqueue(&mut e, 2);
    e.take_next();
    e.position = 19.5;
    for n in [0, 1, 2, 3, 5, u8::MAX] {
        assert!(e.retry(n, &anyhow::anyhow!("getaddrinfo failed")));
        assert_eq!(e.snapshot()["now"]["eid"], first);
        assert_eq!(e.snapshot()["now"]["reconnecting"], true);
        assert_eq!(e.elapsed(), 19.5);
        assert!(replies.try_recv().is_err());
    }
    let generation = e.generation;
    e.command(&json!({"cmd":"pause","eid":first}));
    assert!(e.paused && !e.reconnecting && e.generation != generation);
    e.command(&json!({"cmd":"skip","eid":first}));
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().id, next);
    assert!(!e.paused && !e.reconnecting);
    assert_eq!(replies.try_recv().unwrap(), ("1".into(), false));
    assert!(replies.try_recv().is_err());
}

#[test]
fn a_cold_network_outage_preserves_the_unheard_order_until_a_real_decision() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    let first = enqueue(&mut e, 1);
    let next = enqueue(&mut e, 2);
    e.take_next();
    for number in [0, 1, 2, 3, 10] {
        assert!(e.retry(number, &anyhow::anyhow!("YouTube не ответил вовремя")));
        assert_eq!(e.current.as_ref().unwrap().id, first);
        assert!(e.log.is_empty() && replies.try_recv().is_err());
    }
    assert!(e.reconnecting);
    assert_eq!(e.notices.len(), 1);
    assert_eq!(e.orders[0].id, next);
    assert!(!e.retry(11, &music::Unavailable("rights".into()).into()));
    assert_eq!(replies.try_recv().unwrap(), ("1".into(), false));
    assert!(replies.try_recv().is_err());
    assert_eq!(e.orders[0].id, next);
}

#[test]
fn failed_reconnect_keeps_order_position_and_next_item() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut answers) = App::new(dir.path());
    let mut e = app.inner.lock();
    let first = enqueue(&mut e, 1);
    let next = enqueue(&mut e, 2);
    e.take_next();
    e.position = 45.25;
    e.current.as_mut().unwrap().heard = 45.25;
    assert!(e.retry(0, &anyhow::anyhow!("reset")));
    assert!(e.retry(1, &anyhow::anyhow!("timeout")));
    assert!(!e.retry(2, &anyhow::anyhow!("HTTP Error 404: not found")));
    assert_eq!(e.snapshot()["now"]["eid"], first);
    assert_eq!(e.snapshot()["queue"][0]["eid"], next);
    assert_eq!(e.elapsed(), 45.25);
    assert!(e.paused);
    assert!(answers.try_recv().is_err());
    assert!(e.log.is_empty());
    e.command(&json!({"cmd":"pause"}));
    assert!(!e.paused);
    assert_eq!(e.elapsed(), 45.25);
    e.finish(true);
    assert_eq!(answers.try_recv().unwrap(), ("1".into(), true));
    e.take_next();
    assert_eq!(e.snapshot()["now"]["eid"], next);
    assert_eq!(e.elapsed(), 0.);
}

#[test]
fn explicit_skip_remove_and_history_answer_once() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut answers) = App::new(dir.path());
    let mut e = app.inner.lock();
    enqueue(&mut e, 1);
    enqueue(&mut e, 2);
    let id = enqueue(&mut e, 3);
    e.take_next();
    e.command(&json!({"cmd":"remove","eid":id}));
    e.command(&json!({"cmd":"remove","eid":id}));
    assert_eq!(answers.try_recv().unwrap(), ("3".into(), false));
    e.current.as_mut().unwrap().heard = 29.;
    e.command(&json!({"cmd":"seek","t":60}));
    e.command(&json!({"cmd":"skip"}));
    assert_eq!(answers.try_recv().unwrap(), ("1".into(), false));
    e.take_next();
    e.current.as_mut().unwrap().heard = 30.;
    e.command(&json!({"cmd":"seek","t":0}));
    e.command(&json!({"cmd":"skip"}));
    assert_eq!(answers.try_recv().unwrap(), ("2".into(), true));
    e.back();
    e.finish(true);
    assert!(answers.try_recv().is_err());
    assert!(e.log.iter().all(|v| v["status"] == "pending"));
    let reboot = App::new(dir.path()).0;
    let mut restarted = reboot.inner.lock();
    assert_eq!(
        restarted.pending_answers(),
        [("3".into(), false), ("1".into(), false), ("2".into(), true)]
    );
    restarted.confirm_order("1", false);
    restarted.confirm_order("2", true);
    restarted.confirm_order("3", false);
    restarted.confirm_order("2", false);
    assert!(restarted.pending_answers().is_empty());
    let items = App::new(dir.path()).0.inner.lock().history()["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 3);
    assert_eq!(items[0]["status"], "played");
    assert_eq!(items[1]["status"], "refund");
}

#[test]
fn seeking_without_audio_does_not_spend_points_and_logout_drains_orders() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    for i in 1..=3 {
        enqueue(&mut e, i);
    }
    e.take_next();
    e.command(&json!({"cmd":"seek","t":60}));
    e.command(&json!({"cmd":"skip"}));
    assert_eq!(replies.try_recv().unwrap(), ("1".into(), false));
    e.take_next();
    e.cancel_orders();
    assert!(e.current.is_none() && e.orders.is_empty());
    assert!(replies.try_recv().is_err());
    assert_eq!(e.pending_answers().len(), 3);
    e.confirm_order("1", true);
    assert_eq!(e.log[0]["status"], "played");
    assert_eq!(e.pending_answers().len(), 2);
}

#[test]
fn pending_decision_survives_history_rotation() {
    let mut log = VecDeque::from([json!({"oid":"unconfirmed","status":"pending"})]);
    log.extend((0..201).map(|id| json!({"id":id,"status":"played"})));
    Engine::trim_history(&mut log);
    assert_eq!(log.len(), 201);
    assert_eq!(log[0]["oid"], "unconfirmed");
    assert_eq!(log[1]["id"], 1);
}

#[test]
fn playlist_commands_follow_the_url_after_a_drag() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, vec![track(1), track(2), track(3)]);
    e.command(&json!({"cmd":"pl_move","url":track(1)["url"],"from":1,"to":2}));
    assert_eq!(e.lib.get(&pid).unwrap().tracks[2], track(1));
    e.command(&json!({"cmd":"pl_play","url":track(1)["url"],"index":0}));
    assert_eq!(e.snapshot()["now"]["title"], "Song 1");
    assert_eq!(e.snapshot()["now"]["liked"], true);
    e.command(&json!({"cmd":"like"}));
    assert_eq!(e.snapshot()["now"]["liked"], false);
    e.command(&json!({"cmd":"like"}));
    assert_eq!(e.snapshot()["now"]["liked"], true);
    let err = e
        .command(&json!({"cmd":"pl_play","url":track(4)["url"],"index":1}))
        .unwrap();
    assert!(err["error"].is_string());
    assert_eq!(e.snapshot()["now"]["title"], "Song 1");
}

#[test]
fn interrupted_playlist_resumes_and_controls_invalidate_decoder() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, vec![track(1), track(2)]);
    e.take_next();
    let old = e.generation;
    e.position = 40.;
    let order = enqueue(&mut e, 3);
    e.command(&json!({"cmd":"play_now","eid":order}));
    assert_ne!(old, e.generation);
    assert_eq!(e.elapsed(), 0.);
    assert_eq!(e.snapshot()["now"]["playing"], false);
    assert!(e.meter().levels().is_empty());
    e.finish(true);
    e.take_next();
    assert_eq!(e.snapshot()["now"]["title"], "Song 1");
    assert_eq!(e.elapsed(), 39.);
    e.command(&json!({"cmd":"pause"}));
    e.command(&json!({"cmd":"seek","t":500}));
    assert_eq!(e.elapsed(), 179.5);
    e.command(&json!({"cmd":"pause"}));
    e.command(&json!({"cmd":"back"}));
    assert_eq!(e.elapsed(), 0.);
    e.command(&json!({"cmd":"skip"}));
    e.take_next();
    assert_eq!(e.snapshot()["now"]["title"], "Song 2");
    e.command(&json!({"cmd":"back"}));
    assert_eq!(e.snapshot()["now"]["kind"], "replay");
    assert_eq!(e.snapshot()["now"]["title"], "Song 1");
}

#[test]
fn youtube_verification_keeps_the_current_song_for_retry_or_skip() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    let first = json!({"title":"Song 1","url":"https://youtu.be/abcdef12345"});
    e.lib.add(&pid, vec![first, track(2)]);
    e.take_next();
    let id = e.current.as_ref().unwrap().id;
    let blocked = music::extraction_error(
        "ERROR: [youtube] abcdef12345: Sign in to confirm you’re not a bot. Use --cookies",
    );
    let blocked = blocked.context("YouTube verification. SoundCloud timed out");
    assert!(!e.retry(0, &blocked));
    assert!(e.paused && !e.reconnecting);
    assert_eq!(e.notices.len(), 1);
    assert!(!e.notices[0]["text"].as_str().unwrap().contains("cookies"));
    let prompt = e.snapshot()["youtube_prompt"].clone();
    assert_eq!(prompt["eid"], id);
    assert!(prompt["id"].is_u64());
    assert!(e.widget_snapshot().get("youtube_prompt").is_none());
    e.command(&json!({"cmd":"pause","eid":id}));
    assert!(!e.paused);
    assert!(e.snapshot()["youtube_prompt"].is_null());
    assert_eq!(e.current.as_ref().unwrap().id, id);
    assert!(!e.retry(0, &blocked));
    assert_ne!(e.snapshot()["youtube_prompt"]["id"], prompt["id"]);
    e.command(&json!({"cmd":"skip","eid":id}));
    e.take_next();
    assert!(e.snapshot()["youtube_prompt"].is_null());
    assert_eq!(e.snapshot()["now"]["title"], "Song 2");
}

#[tokio::test]
async fn youtube_signin_keeps_the_resume_position_and_personal_queue() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    e.enqueue_manual(json!({"title":"Current","url":"https://youtu.be/abcdef12345"}));
    e.enqueue_manual(track(2));
    e.take_next();
    e.position = 23.5;
    let id = e.current.as_ref().unwrap().id;
    assert!(!e.retry(0, &music::YoutubeVerification.into()));
    assert!(e.paused);
    assert_eq!(e.snapshot()["youtube_prompt"]["eid"], id);
    assert_eq!(e.position, 23.5);
    assert_eq!(e.orders.front().unwrap().meta["title"], "Song 2");
    e.command(&json!({"cmd":"pause","eid":id}));
    assert_eq!(e.position, 23.5);
    assert!(e.snapshot()["youtube_prompt"].is_null());
}

#[tokio::test]
async fn youtube_signin_preserves_live_selection_and_rejects_stale_requests() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let request = {
        let mut e = app.inner.lock();
        let pid = e.lib.active.clone();
        e.lib.add(
            &pid,
            vec![
                track(1),
                json!({"title":"Chosen","url":"https://youtu.be/abcdef12345"}),
                track(3),
            ],
        );
        e.take_next();
        let selected = e.predict_song(&pid, 1).unwrap();
        let eid = selected.id;
        e.arm(Mode::Playlist, selected);
        assert!(e.challenge_selection());
        let view = e.snapshot();
        assert_eq!(view["now"]["title"], "Song 1");
        assert_eq!(view["youtube_prompt"]["eid"], eid);
        assert_eq!(view["youtube_prompt"]["title"], "Chosen");
        assert!(e.selection.is_none() && !e.paused);
        json!({"instance": e.instance, "eid":eid,"prompt":view["youtube_prompt"]["id"],"source":"bad:profile"})
    };
    assert!(Engine::youtube(&app.inner, &request).await.is_err());
    {
        let mut e = app.inner.lock();
        assert!(e.skip_live());
        assert_eq!(e.selection.as_ref().unwrap().item.meta["title"], "Song 3");
        assert!(e.snapshot()["youtube_prompt"].is_null());
    }
    let mut stale = request;
    stale["source"] = json!("chrome");
    assert!(Engine::youtube(&app.inner, &stale).await.is_err());
}

#[tokio::test]
async fn youtube_verification_does_not_fan_out_or_hold_viewer_orders() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    let songs = (0..6)
        .map(|n| json!({"title":format!("Song {n}"),"url":format!("https://youtu.be/{n:011}")}))
        .collect();
    e.lib.add(&pid, songs);
    e.take_next();
    e.prefetch_next();
    assert!(e.upcoming.is_empty());
    let first = enqueue(&mut e, 1);
    let second = enqueue(&mut e, 2);
    let blocked = music::extraction_error(
        "ERROR: [youtube] abcdef12345: Sign in to confirm you're not a bot",
    );
    assert!(!e.retry(0, &blocked));
    assert!(!e.paused);
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().id, first);
    assert!(!e.retry(0, &blocked));
    assert_eq!(replies.try_recv().unwrap(), ("1".into(), false));
    assert!(replies.try_recv().is_err());
    assert!(e.snapshot()["youtube_prompt"].is_null());
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().id, second);
}

#[test]
fn playlist_stops_after_three_unavailable_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, vec![track(1), track(2), track(3)]);
    for n in 1..=3 {
        e.take_next();
        assert_eq!(e.snapshot()["now"]["title"], track(n)["title"]);
        e.failed("offline");
    }
    assert!(e.paused);
    assert!(e.current.is_none());
}

// Regular WAV with valid headers and silent samples. The initial CDN response
// ends cleanly at 0.75 s even though the catalog specifies 3 s.
fn wav(frames: u32) -> Vec<u8> {
    let bytes = frames * 4;
    let mut v = b"RIFF".to_vec();
    v.extend((36 + bytes).to_le_bytes());
    v.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    v.extend(44100u32.to_le_bytes());
    v.extend(176400u32.to_le_bytes());
    v.extend(b"\x04\0\x10\0data");
    v.extend(bytes.to_le_bytes());
    v.resize(v.len() + bytes as usize, 0);
    v
}

async fn full(headers: axum::http::HeaderMap) -> axum::response::Response {
    wav_response(headers, &wav(44100 * 3))
}

fn wav_response(headers: axum::http::HeaderMap, data: &[u8]) -> axum::response::Response {
    use axum::http::header;
    let mut response = axum::response::Response::builder()
        .header(header::CONTENT_TYPE, "audio/wav")
        .header(header::ACCEPT_RANGES, "bytes");
    let offset = headers.get(header::RANGE).and_then(|v| {
        v.to_str()
            .ok()?
            .strip_prefix("bytes=")?
            .split('-')
            .next()?
            .parse::<usize>()
            .ok()
    });
    if let Some(start) = offset {
        response = response.status(206).header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{}", data.len() - 1, data.len()),
        );
    }
    response
        .body(data[offset.unwrap_or_default()..].to_vec().into())
        .unwrap()
}

#[tokio::test]
#[ignore = "Requires FFmpeg and an audio output. Uses a private loopback server and silence."]
async fn arriving_orders_are_cached_while_playing_and_switch_offline() {
    use axum::{Router, routing::get};
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let routes = Router::new().route("/{name}", get(full));
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let add = |engine: &mut Engine, n| {
        let id = enqueue(engine, n);
        let item = engine.orders.back_mut().unwrap();
        let url = format!("{base}/{n}.wav");
        item.meta["url"] = json!(url);
        item.meta["duration"] = json!(3.);
        let t = Track {
            initial: None,
            secondary: None,
            checked: Instant::now(),
            meta: item.meta.clone(),
            site: "localhost".into(),
            audio: Stream {
                url,
                headers: String::new(),
            },
            video: None,
            proxy: String::new(),
        };
        assert!(item.ready.set(Ok(Arc::new(t))).is_ok());
        id
    };
    let first = {
        let mut engine = app.inner.lock();
        engine.s["music_sites"] = json!(["127.0.0.1"]);
        engine.s["normalize"] = json!(false);
        engine.s["volume_self"] = json!(0.);
        add(&mut engine, 1)
    };
    let worker = tokio::spawn(run(app.inner.clone()));
    let wait_playing = async |id: u64| {
        timeout(Duration::from_secs(3), async {
            loop {
                let state = app.inner.lock().snapshot();
                if state["now"]["playing"] == true && state["now"]["eid"] == id {
                    break;
                }
                sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap()
    };
    wait_playing(first).await;
    let (cache, third) = {
        let mut e = app.inner.lock();
        add(&mut e, 2);
        add(&mut e, 3);
        let third = add(&mut e, 4);
        add(&mut e, 5);
        add(&mut e, 6);
        add(&mut e, 7);
        e.command(&json!({"cmd":"q_move","eid":third,"to":0}));
        e.wake();
        (e.cache.clone(), third)
    };
    timeout(Duration::from_secs(3), async {
        while [2, 3, 4, 5, 6]
            .iter()
            .any(|n| cache.file(&url_key(&format!("{base}/{n}.wav"))).is_none())
        {
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    assert!(cache.file(&url_key(&format!("{base}/7.wav"))).is_none());
    assert_eq!(app.inner.lock().snapshot()["now"]["eid"], first);
    server.abort();
    let _ = server.await;
    app.inner.lock().command(&json!({"cmd":"skip"}));
    wait_playing(third).await;
    assert_eq!(replies.try_recv().unwrap(), ("1".into(), false));
    assert!(replies.try_recv().is_err());
    worker.abort();
}

#[tokio::test]
#[ignore = "Requires FFmpeg and an audio output. Uses a private loopback server and muted audio."]
async fn cached_order_survives_offline_catalog_and_missing_cable() {
    use axum::{Router, routing::get};
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/audio.wav", listener.local_addr().unwrap());
    let routes = Router::new().route(
        "/audio.wav",
        get(async || {
            let mut bytes = wav(44100);
            for (i, pair) in bytes[44..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let val = (3000. * (i as f64 * std::f64::consts::TAU * 440. / 44100.).sin()) as i16;
                pair[..2].copy_from_slice(&val.to_le_bytes());
                pair[2..].copy_from_slice(&val.to_le_bytes());
            }
            ([("content-type", "audio/wav")], bytes)
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let meta = json!({"url":url,"title":"Offline copy","duration":1.,"repeatable":true});
    let track = Arc::new(Track {
        initial: None,
        secondary: None,
        checked: Instant::now(),
        meta: meta.clone(),
        audio: Stream {
            url: url.clone(),
            headers: String::new(),
        },
        site: "localhost".into(),
        video: None,
        proxy: String::new(),
    });
    let cache = app.inner.lock().cache.clone();
    let key = url_key(&url);
    cache.fetch(key.clone(), track.clone(), 1., false);
    timeout(Duration::from_secs(8), async {
        while cache.file(&key).is_none() {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    server.abort();
    let _ = server.await;
    {
        let mut e = app.inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        e.received("again", "tester", &url);
    }
    let result = timeout(
        Duration::from_millis(300),
        validate(app.inner.clone(), "again".into(), url.clone()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.0["title"], "Offline copy");
    assert!(Arc::ptr_eq(&result.1.unwrap(), &track));
    let generation = {
        let mut e = app.inner.lock();
        e.checking.remove("again");
        e.s["device_stream"] = json!("__missing_stream_device_for_test__");
        e.s["volume_self"] = json!(0.);
        e.s["normalize"] = json!(false);
        let order = e.entry(Origin::Order("offline".into()), meta, "tester".into());
        assert!(order.ready.get().is_none());
        e.select_entry(order, 0.);
        e.paused = false;
        assert_eq!(e.snapshot()["now"]["cached"], true);
        assert!(e.widget_snapshot()["now"].get("cached").is_none());
        e.current.as_mut().unwrap().meta["duration"] = json!(35.);
        e.command(&json!({"cmd":"seek","t":34.5}));
        assert!((e.position - 0.5).abs() < 0.01);
        e.command(&json!({"cmd":"seek","t":0.}));
        e.generation
    };
    play_current(&app.inner, generation).await;
    let generation = {
        let mut e = app.inner.lock();
        assert!(e.paused);
        assert_eq!(e.session, 1);
        assert_eq!(e.current.as_ref().unwrap().heard, 0.);
        assert_eq!(e.current.as_ref().unwrap().gain, Some(0.));
        assert!(replies.try_recv().is_err());
        assert!(cache.file(&key).is_some());
        assert!(!dir.path().join("loudness.json").exists());
        e.s["device_stream"] = json!("");
        e.s["normalize"] = json!(true);
        cache.fetch(key.clone(), track.clone(), 1., true);
        e.command(&json!({"cmd":"pause"}));
        e.generation
    };
    timeout(Duration::from_secs(8), async {
        while cache.gain(&key).is_none() {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    play_current(&app.inner, generation).await;
    assert_eq!(replies.try_recv().unwrap(), ("offline".into(), true));
    assert_eq!(app.inner.lock().previous.back().unwrap().gain, Some(0.));
    assert!(dir.path().join("loudness.json").exists());
}

#[tokio::test]
#[ignore = "Uses a loopback outage, FFmpeg and muted Windows audio"]
async fn auto_resume_waits_out_a_long_outage_and_answers_once() {
    use axum::{Router, response::IntoResponse, routing::get};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/music.wav", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let requests = count.clone();
    let routes = Router::new().route(
        "/music.wav",
        get(move |headers| {
            let n = requests.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 0 {
                    return ([("content-type", "audio/wav")], wav(33075)).into_response();
                }
                // Both cache attempts and the two normal playback retries fail.
                if n <= 4 {
                    return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                full(headers).await
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let id = {
        let mut e = app.inner.lock();
        e.s["volume_self"] = json!(0.);
        e.s["volume_stream"] = json!(0.);
        e.s["music_sites"] = json!(["127.0.0.1"]);
        let mut item = regression::local(&mut e, Origin::Order("resume".into()), url.clone());
        let id = item.id;
        let track = Arc::get_mut(&mut item.ready)
            .unwrap()
            .get_mut()
            .unwrap()
            .as_mut()
            .unwrap();
        Arc::get_mut(track).unwrap().meta["direct_format"] = json!("wav");
        e.select_entry(item, 0.);
        id
    };
    let worker = tokio::spawn(run(app.inner.clone()));
    let start = Instant::now();
    let mut interrupted = false;
    timeout(Duration::from_secs(14), async {
        loop {
            {
                let e = app.inner.lock();
                assert_eq!(e.current.as_ref().unwrap().id, id);
                assert!(!e.paused && replies.try_recv().is_err());
                interrupted |= e.reconnecting;
                if interrupted && e.session == 2 && e.playback.live() && !e.reconnecting {
                    assert!((e.position - 0.75).abs() < 0.001);
                    assert!(e.current.as_ref().unwrap().live_gain.is_some());
                    println!(
                        "resumed at {:.3} s after {:?}, {} requests",
                        e.position,
                        start.elapsed(),
                        count.load(Ordering::SeqCst)
                    );
                    break;
                }
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(5), replies.recv())
            .await
            .unwrap(),
        Some(("resume".into(), true))
    );
    assert!(replies.try_recv().is_err());
    assert_eq!(app.inner.lock().log.len(), 1);
    worker.abort();
    server.abort();
}

#[tokio::test]
#[ignore = "Requires yt-dlp, FFmpeg and an audio output. Only silence is rendered."]
async fn real_decoder_recovers_short_stream_without_finishing_early() {
    check_recovery(3.).await;
}

#[tokio::test]
#[ignore = "Requires yt-dlp, FFmpeg and an audio output. Only silence is rendered."]
async fn real_decoder_recovers_without_catalogue_duration() {
    check_recovery(0.).await;
}

async fn check_recovery(duration: f64) {
    use axum::{Router, routing::get};
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let routes = Router::new().route("/full.wav", get(full)).route(
        "/short.wav",
        get(async || ([("content-type", "audio/wav")], wav(33075))),
    );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let (id, generation, key) = {
        let mut engine = app.inner.lock();
        engine.s["volume_self"] = json!(0.);
        engine.s["music_sites"] = json!(["127.0.0.1"]);
        engine.s["music_max_minutes"] = json!(0);
        let meta = json!({"title":"Test","duration":duration,"url":format!("{base}/full.wav")});
        let item = engine.entry(Origin::Order("oid".into()), meta.clone(), "tester".into());
        let track = Track {
            initial: None,
            secondary: None,
            checked: Instant::now(),
            meta,
            site: "localhost".into(),
            audio: Stream {
                url: format!("{base}/short.wav"),
                headers: String::new(),
            },
            proxy: String::new(),
            video: None,
        };
        assert!(item.ready.set(Ok(Arc::new(track))).is_ok());
        let (id, key) = (item.id, item.key());
        engine.select_entry(item, 0.);
        (id, engine.generation, key)
    };
    let run = tokio::spawn(super::run(app.inner.clone()));
    timeout(Duration::from_secs(20), async {
        loop {
            let state = app.inner.lock().snapshot();
            assert_eq!(state["now"]["eid"], id);
            assert!(replies.try_recv().is_err());
            if state["now"]["session"] == 2 && state["now"]["playing"] == true {
                let engine = app.inner.lock();
                assert_eq!(engine.generation, generation);
                assert!((engine.position - 0.75).abs() < 0.001);
                break;
            }
            assert_ne!(state["paused"], true, "{state}");
            sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap();
    let result = timeout(Duration::from_secs(6), replies.recv())
        .await
        .unwrap();
    assert_eq!(result, Some(("oid".into(), true)));
    let e = app.inner.lock();
    assert_eq!(e.session, 2);
    assert_eq!(e.log.len(), 1);
    assert!(e.cache.file(&key).is_some());
    run.abort();
    server.abort();
}

#[path = "latency.rs"]
mod latency;
#[path = "regression.rs"]
mod regression;
#[path = "switching.rs"]
mod switching;
