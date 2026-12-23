use super::*;
use std::fs;

#[test]
fn dock_shows_measurements_only_for_the_current_mixed_song() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, vec![track(1), track(2)]);
    e.take_next();
    let url = e.current.as_ref().unwrap().url().to_owned();
    let mut measured = track(1);
    measured["mix_bpm"] = json!(113);
    measured["mix_key"] = json!("8A");
    e.lib
        .apply_mix(&pid, vec![track(2), measured], vec![1, 0], &url, false);
    let current = e.now(true).unwrap();
    assert_eq!(current["mix_bpm"], 113);
    assert_eq!(current["mix_key"], "8A");
    assert!(e.now(false).unwrap().get("mix_key").is_none());
    e.lib.restore_order(&pid, &url);
    assert!(e.now(true).unwrap().get("mix_bpm").is_none());
    assert_eq!(e.now(true).unwrap()["eid"], current["eid"]);
}

#[test]
fn repeated_next_does_not_refund_an_unheard_request() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, (1..=4).map(track).collect());
    e.take_next();
    let first = enqueue(&mut e, 5);
    let second = enqueue(&mut e, 6);
    assert!(e.skip_live());
    assert!(e.skip_live());
    assert_eq!(e.orders.len(), 2);
    assert_eq!(e.snapshot()["pending"]["eid"], second);
    assert_eq!(e.orders[0].id, first);
    assert!(e.log.is_empty() && replies.try_recv().is_err());
    e.finish(true);
    assert_eq!(e.current.as_ref().unwrap().id, second);
    assert_eq!(e.orders[0].id, first);
    assert!(replies.try_recv().is_err());
}

#[test]
fn rapid_next_can_reach_the_playlist_past_a_stalled_queue_without_losing_it() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    e.s["orders_first"] = json!(false);
    let pid = e.lib.active.clone();
    e.lib.add(&pid, (1..=4).map(track).collect());
    e.take_next();
    let order = enqueue(&mut e, 5);
    for title in ["Song 5", "Song 2", "Song 3"] {
        assert!(e.skip_live());
        let state = e.snapshot();
        assert_eq!(state["pending"]["title"], title);
        assert_eq!(state["queue"][0]["eid"], order);
        assert_eq!(state["now"]["title"], "Song 1");
    }
    e.finish(true);
    assert_eq!(e.current.as_ref().unwrap().meta, track(3));
    assert_eq!(e.orders[0].id, order);
    assert!(replies.try_recv().is_err());
    e.s["orders_first"] = json!(true);
    assert!(e.skip_live());
    let token = e.target();
    assert!(e.skip_live());
    assert_eq!(e.target(), token);
    assert_eq!(e.snapshot()["pending"]["eid"], order);
}

#[test]
fn rapid_skips_advance_once_and_pending_selection_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, (1..=4).map(track).collect());
    e.take_next();
    assert!(e.skip_live());
    let token = e.target();
    assert_eq!(e.selection.as_ref().unwrap().item.meta, track(2));
    assert!(e.skip_live());
    assert_ne!(token, e.target());
    assert_eq!(
        e.snapshot()["next"],
        "Song 2",
        "pending skip moved the actual playlist"
    );
    assert_eq!(e.snapshot()["pending"]["title"], "Song 3");
    assert!(e.widget_snapshot().get("pending").is_none());
    assert_eq!(e.selection.as_ref().unwrap().item.meta, track(3));
    assert_eq!(e.current.as_ref().unwrap().meta, track(1));
    e.finish(true); // the old song ran out while the new decoder was starting
    assert_eq!(e.current.as_ref().unwrap().meta, track(3));
    assert_eq!(e.previous.len(), 1);
    assert_eq!(e.lookahead()[0].meta, track(4));

    let removed = enqueue(&mut e, 5);
    assert!(e.skip_live());
    e.command(&json!({"cmd":"remove","eid":removed})).unwrap();
    assert!(!e.valid_choice(e.selection.as_ref().unwrap()));
    assert_eq!(replies.try_recv().unwrap(), ("5".to_string(), false));
    e.finish(true);
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().meta, track(4));
    assert!(e.skip_live());
    e.command(&json!({"cmd":"pause"})).unwrap();
    assert!(e.paused && e.target().is_none());
    assert_eq!(e.current.as_ref().unwrap().meta, track(4));
    assert!(replies.try_recv().is_err());
}

#[tokio::test]
async fn local_test_order_uses_rules_and_priority_without_a_redemption() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let url = "https://www.youtube.com/watch?v=abcdef12345";
    {
        let mut e = app.inner.lock();
        e.s["orders_first"] = json!(true);
        let pid = e.lib.active.clone();
        let mut song = local(&mut e, Origin::Playlist(pid), url.into());
        let ready = Arc::get_mut(&mut song.ready).unwrap().get_mut().unwrap();
        let t = Arc::get_mut(ready.as_mut().unwrap()).unwrap();
        t.meta["repeatable"] = json!(true);
        t.meta["duration"] = json!(120.);
        e.select_entry(song, 0.);
    }
    test_order(app.inner.clone(), url.into()).await.unwrap();
    {
        let mut e = app.inner.lock();
        let id = e.immediate().unwrap().id;
        assert_eq!(e.snapshot()["queue"][0]["kind"], "test");
        assert_eq!(e.snapshot()["queue"][0]["refundable"], false);
        assert_eq!(e.added["status"], "accepted");
        assert_eq!(e.order_count(), 0);
        e.play_now(id);
        assert_eq!(e.widget_snapshot()["now"]["kind"], "order");
        assert_eq!(e.widget_snapshot()["now"]["user"], "Тест");
        e.finish(true);
        e.s["blacklist"] = json!([url]);
    }
    assert!(test_order(app.inner.clone(), url.into()).await.is_err());
    let e = app.inner.lock();
    assert!(e.log.is_empty() && e.orders.is_empty());
    assert!(replies.try_recv().is_err());
}

#[test]
fn panel_previews_only_four_playlist_tracks_without_consuming_or_exposing_them() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, (1..=6).map(track).collect());
    e.lib.set_pos(&pid, 4);
    let state = e.snapshot();
    assert_eq!(state["next"], "Song 5");
    assert_eq!(state["active_name"], e.lib.get(&pid).unwrap().name);
    let preview = state["upcoming"].as_array().unwrap();
    assert_eq!(preview.len(), 4);
    for (item, expected) in preview.iter().zip([5, 6, 1, 2]) {
        assert_eq!(item["url"], track(expected)["url"]);
    }
    assert!(e.widget_snapshot().get("upcoming").is_none());
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().meta, track(5));
    let name = e.lib.get(&pid).unwrap().name.clone();
    e.lib.create(&name, true, "");
    assert_eq!(e.snapshot()["now"]["playlist_id"], pid);
    assert!(e.widget_snapshot()["now"].get("playlist_id").is_none());
}

#[test]
fn background_ending_during_priority_preparation_keeps_the_marked_request_next() {
    for action in ["completed", "skip", "failed", "paused", "disabled"] {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let mut e = app.inner.lock();
        let pid = e.lib.active.clone();
        e.lib.add(&pid, vec![track(1)]);
        e.take_next();
        e.s["orders_first"] = json!(action != "disabled");
        e.paused = action == "paused";
        e.enqueue_manual(track(2));
        let manual = e.orders[0].id;
        let first = enqueue(&mut e, 3);
        let second = enqueue(&mut e, 4);
        let priority = !matches!(action, "paused" | "disabled");
        assert_eq!(
            e.snapshot()["priority_eid"],
            json!(priority.then_some(first))
        );
        match action {
            "completed" => e.finish(true),
            "failed" => e.failed("unavailable"),
            _ => {
                e.command(&json!({"cmd":"skip"}));
            }
        }
        e.take_next();
        assert_eq!(e.current.as_ref().unwrap().id, first, "{action}");
        assert_eq!(e.orders[0].id, second, "{action}");
        assert_eq!(e.orders[1].id, manual, "{action}");
    }
}

#[test]
fn interrupted_song_keeps_its_position_when_another_track_moves_ahead() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, vec![track(1), track(2)]);
    e.take_next();
    let background = e.current.as_ref().unwrap().id;
    e.position = 90.;
    let order = enqueue(&mut e, 3);
    e.play_now(order);
    let drag = json!({"cmd":"pl_move", "id":pid, "url":track(2)["url"], "target":track(1)["url"],
        "upcoming":[track(1)["url"],track(2)["url"]]});
    assert_eq!(e.command(&drag), Some(json!({})));
    e.discard_stale_resume();
    assert_eq!(e.lookahead()[1].id, background);
    e.finish(true);
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().meta, track(2));
    assert_eq!(e.elapsed(), 0.);
    assert_eq!(e.lookahead()[0].id, background);
    e.finish(true);
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().id, background);
    assert_eq!(e.elapsed(), 89.);
    assert!(e.resume.is_none());
}

#[tokio::test]
async fn nested_interruptions_resume_each_song_unless_its_position_was_cancelled() {
    for action in ["resume", "remove", "switch", "play"] {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let mut e = app.inner.lock();
        let pid = e.lib.active.clone();
        e.lib.add(&pid, vec![track(1), track(2)]);
        e.take_next();
        e.position = 90.;
        let current = e.current.as_mut().unwrap();
        current.heard = 90.;
        current.gain = Some(0.);
        current.live_gain = Some(crate::audio::LiveGain::default());
        let first = enqueue(&mut e, 3);
        e.play_now(first);
        e.lib.move_upcoming(&pid, 1, 0);
        e.discard_stale_resume();
        e.finish(true);
        e.take_next();
        assert_eq!(e.current.as_ref().unwrap().meta, track(2));
        e.position = 45.;
        let second = enqueue(&mut e, 4);
        e.play_now(second);
        assert_eq!(e.lookahead()[1].resume_at, 89.);
        match action {
            "remove" => {
                e.lib.remove(&pid, string(&track(1), "url"));
                e.discard_stale_resume();
                e.lib.add(&pid, vec![track(1)]);
            }
            "switch" => {
                e.lib.create("Other", true, "");
                e.discard_stale_resume();
                e.lib.select(&pid);
            }
            "play" => {
                let item = e.lookahead().remove(1);
                assert_eq!(item.heard, 90.);
                e.upcoming.push(Preload {
                    item,
                    task: tokio::spawn(async {}),
                    promoted: tokio::sync::watch::channel(false).0,
                });
                e.command(&json!({"cmd":"pl_play","id":pid,"url":track(1)["url"]}));
                assert_eq!(e.current.as_ref().unwrap().meta, track(1));
                assert_eq!(e.elapsed(), 0.);
                assert_eq!(e.current.as_ref().unwrap().heard, 0.);
                assert_eq!(e.current.as_ref().unwrap().resume_at, 0.);
                assert!(e.resume.is_none() && e.earlier.is_empty());
                assert_eq!(e.orders[0].id, second);
                continue;
            }
            _ => {}
        }
        e.finish(true);
        e.take_next();
        assert_eq!(e.current.as_ref().unwrap().meta, track(2));
        assert_eq!(e.elapsed(), if action == "switch" { 0. } else { 44. });
        let expected = if action == "resume" { 89. } else { 0. };
        assert_eq!(e.lookahead()[0].resume_at, expected);
        e.finish(true);
        e.take_next();
        assert_eq!(e.current.as_ref().unwrap().meta, track(1));
        assert_eq!(e.elapsed(), expected);
        assert_eq!(
            e.current.as_ref().unwrap().live_gain.is_some(),
            action == "resume"
        );
        assert!(e.resume.is_none() && e.earlier.is_empty());
    }
}

#[test]
fn removing_or_switching_away_from_an_interrupted_song_discards_its_position() {
    for remove in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let mut e = app.inner.lock();
        let pid = e.lib.active.clone();
        let other = e.lib.create("Other", false, "");
        e.lib.add(&pid, vec![track(1)]);
        e.lib.add(&other, vec![track(1)]);
        e.take_next();
        e.position = 90.;
        let order = enqueue(&mut e, 2);
        e.play_now(order);
        if remove {
            e.lib.remove(&pid, string(&track(1), "url"));
        } else {
            e.lib.select(&other);
        }
        e.discard_stale_resume();
        assert!(e.resume.is_none());
        if remove {
            e.lib.add(&pid, vec![track(1)]);
        } else {
            e.lib.select(&pid);
        }
        e.finish(true);
        e.take_next();
        assert_eq!(e.elapsed(), 0.);
    }
}

#[test]
fn upcoming_drag_wraps_during_an_order_and_rejects_stale_or_hidden_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, (1..=6).map(track).collect());
    e.lib.set_pos(&pid, 4);
    let order = enqueue(&mut e, 7);
    e.take_next();
    let urls = |nums: [u8; 4]| nums.map(|n| track(n)["url"].clone());
    let mut drag = json!({"cmd":"pl_move","instance":e.instance,"id":pid,
        "upcoming":urls([5,6,1,2]),"url":track(5)["url"],"target":track(1)["url"],"after":true});
    assert_eq!(e.command(&drag), Some(json!({})));
    let p = e.lib.get(&pid).unwrap();
    assert_eq!(p.pos, 4);
    assert_eq!(p.tracks.as_slice(), [5, 2, 3, 4, 6, 1].map(track));
    assert_eq!(e.current.as_ref().unwrap().id, order);
    let rev = e.lib.rev;
    assert!(e.command(&drag).unwrap()["error"].is_string());
    drag["upcoming"] = json!(urls([6, 1, 5, 2]));
    for (field, invalid) in [
        ("url", track(3)["url"].clone()),
        ("target", track(4)["url"].clone()),
        ("id", json!("other")),
        ("upcoming", json!([track(6)["url"], track(1)["url"]])),
        ("upcoming", Value::Null),
    ] {
        let mut bad = drag.clone();
        bad[field] = invalid;
        assert!(e.command(&bad).unwrap()["error"].is_string());
    }
    assert_eq!(e.lib.rev, rev);
    assert_eq!(
        e.lib
            .upcoming()
            .map(|t| t["url"].clone())
            .collect::<Vec<_>>(),
        urls([6, 1, 5, 2])
    );
    drag["target"] = track(6)["url"].clone();
    drag["after"] = json!(false);
    assert_eq!(e.command(&drag), Some(json!({})));
    assert_eq!(
        e.lib.get(&pid).unwrap().tracks.as_slice(),
        (1..=6).map(track).collect::<Vec<_>>()
    );
    e.finish(false);
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().meta, track(5));
}

#[test]
fn manual_limit_counts_the_playing_track_but_not_twitch_orders() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    for _ in 0..MAX_MANUAL - 1 {
        assert_eq!(e.enqueue_manual(track(2)), json!({}));
    }
    e.take_next();
    enqueue(&mut e, 1);
    assert_eq!(e.enqueue_manual(track(3)), json!({}));
    assert!(e.enqueue_manual(track(4))["error"].is_string());
    assert_eq!(e.order_count(), 1);
    e.finish(false);
    assert_eq!(e.enqueue_manual(track(4)), json!({}));
    assert_eq!(e.orders.len(), MAX_MANUAL + 1);
    assert!(replies.try_recv().is_err());
}

#[test]
fn manual_entries_share_queue_controls_but_never_twitch_accounting() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    e.s["orders_first"] = json!(true);
    let pid = e.lib.active.clone();
    e.lib.add(&pid, vec![track(1)]);
    e.take_next();
    e.enqueue_manual(track(2));
    let a = e.orders[0].id;
    assert!(e.immediate().is_none());
    let paid = enqueue(&mut e, 3);
    let state = e.snapshot();
    assert_eq!(state["queue"][0]["eid"], paid);
    assert_eq!(state["personal_queue"][0]["eid"], a);
    assert_eq!(state["priority_eid"], paid);
    assert_eq!(e.order_count(), 1);
    e.play_now(paid);
    e.enqueue_manual(track(4));
    let b = e.orders[1].id;
    e.command(&json!({"cmd":"q_move","eid":b,"target":a,"after":false}));
    assert_eq!(e.orders[0].id, b);
    e.command(&json!({"cmd":"play_now","eid":b}));
    assert_eq!(e.snapshot()["now"]["kind"], "manual");
    assert_eq!(e.orders[0].id, paid);
    assert!(e.immediate().is_none());
    e.cancel_orders();
    assert_eq!(e.order_count(), 0);
    assert_eq!(e.current.as_ref().unwrap().id, b);
    assert_eq!(e.orders[0].id, a);
    assert_eq!(e.log.len(), 1);
    e.command(&json!({"cmd":"play_now","eid":a}));
    assert_eq!(e.orders[0].id, b);
    e.command(&json!({"cmd":"remove","eid":b}));
    e.finish(false);
    e.take_next();
    assert_eq!(e.current.as_ref().unwrap().meta, track(1));
    assert!(e.orders.is_empty());
    assert_eq!(e.log.len(), 1);
    assert!(replies.try_recv().is_err());
}

#[test]
fn clear_orders_removes_only_confirmed_waiting_requests_and_saves_once() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    e.lib.add(&pid, vec![track(20)]);
    let playing = enqueue(&mut e, 1);
    let first = enqueue(&mut e, 2);
    let donation = enqueue(&mut e, 4);
    e.orders.back_mut().unwrap().origin = Origin::Donation(Donation {
        label: "DonateX".into(),
        test: false,
    });
    let test = enqueue(&mut e, 5);
    e.orders.back_mut().unwrap().origin = Origin::Test;
    let fulfilled = enqueue(&mut e, 6);
    e.orders.back_mut().unwrap().fulfilled = true;
    let last = enqueue(&mut e, 7);
    e.enqueue_manual(track(3));
    let manual = e.orders.back().unwrap().id;
    e.received("checking", "viewer", "song");
    let checking = e.checking["checking"].id;
    let clear = json!({"cmd":"clear_orders","instance":e.instance,
        "eids":[playing,last,first,manual,donation,test,fulfilled,checking,first]});

    e.take_next();
    let new = enqueue(&mut e, 8);
    let selected = e.orders.front().unwrap().clone();
    e.arm(Mode::Queue, selected);
    let generation = e.generation;
    let rev = e.log_rev;
    assert_eq!(e.command(&clear).unwrap(), json!({"removed":5}));
    assert_eq!(e.current.as_ref().unwrap().id, playing);
    assert_eq!(e.generation, generation);
    assert!(e.selection.is_none());
    assert_eq!(
        e.orders.iter().map(|e| e.id).collect::<Vec<_>>(),
        [new, manual]
    );
    assert_eq!(e.checking["checking"].id, checking);
    assert_eq!(e.lib.peek().unwrap().1, 0);
    assert_eq!(e.log_rev, rev + 1);
    assert_eq!(e.log.len(), 4);
    assert_eq!(e.log[1]["status"], "skipped");
    assert_eq!(e.log[1]["donation"], "DonateX");
    assert_eq!(e.log[2]["status"], "fulfilled");
    let pending = [("2".to_owned(), false), ("7".to_owned(), false)];
    assert_eq!(e.pending_answers(), pending);
    assert_eq!(
        App::new(dir.path()).0.inner.lock().pending_answers(),
        pending
    );
    for reply in pending {
        assert_eq!(replies.try_recv().unwrap(), reply);
    }
    assert_eq!(e.command(&clear).unwrap(), json!({"removed":0}));
    assert!(replies.try_recv().is_err());
    assert_eq!(e.log_rev, rev + 1);
}

#[test]
fn clear_orders_validates_the_entire_snapshot_and_keeps_other_selections() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    let test = enqueue(&mut e, 1);
    e.orders.back_mut().unwrap().origin = Origin::Test;
    let keep = enqueue(&mut e, 2);
    let selected = e.orders.back().unwrap().clone();
    e.arm(Mode::Next, selected);
    let target = e.target();
    let rev = e.log_rev;
    for command in [
        json!({"cmd":"clear_orders","eids":[test]}),
        json!({"cmd":"clear_orders","instance":e.instance.wrapping_add(1),"eids":[test]}),
        json!({"cmd":"clear_orders","instance":e.instance}),
        json!({"cmd":"clear_orders","instance":e.instance,"eids":test}),
        json!({"cmd":"clear_orders","instance":e.instance,"eids":[test, "2"]}),
        json!({"cmd":"clear_orders","instance":e.instance,"eids":[test, -1]}),
    ] {
        assert!(
            e.command(&command)
                .is_none_or(|reply| reply["error"].is_string())
        );
        assert_eq!(e.orders.len(), 2);
    }
    let instance = e.instance;
    let command = |ids: Value| json!({"cmd":"clear_orders","instance":instance,"eids":ids});
    assert_eq!(e.command(&command(json!([]))).unwrap()["removed"], 0);
    assert_eq!(e.command(&command(json!([test]))).unwrap()["removed"], 1);
    assert_eq!(e.target(), target);
    assert_eq!(e.selection.as_ref().unwrap().item.id, keep);
    assert_eq!(e.log_rev, rev);
    assert!(replies.try_recv().is_err());
}

#[test]
fn history_play_preserves_the_live_order_and_never_reissues_a_request() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    let mut e = app.inner.lock();
    let url = "https://youtu.be/0123456789a";
    e.log
        .push_back(json!({"id":81,"url":url,"title":"Earlier","user":"viewer",
        "status":"pending","oid":"old","decision":"played","requester_id":"private"}));
    let original = e.log.clone();
    let live = enqueue(&mut e, 1);
    e.take_next();
    e.playback.airtime_block(false);
    let play = json!({"cmd":"hist_play","instance":e.instance,"hid":81,"url":"https://youtu.be/abcdefghijk"});
    assert_eq!(e.command(&play), Some(json!({})));
    assert_eq!(e.current.as_ref().unwrap().id, live);
    assert_eq!(e.snapshot()["pending"]["title"], "Earlier");
    assert!(e.orders.is_empty());
    let choice = e.selection.take().unwrap();
    assert!(e.valid_choice(&choice));
    e.activate(choice, false);
    let song = e.current.as_ref().unwrap();
    assert!(matches!(song.origin, Origin::Manual));
    assert_eq!(song.url(), url);
    assert!(song.user.is_empty() && song.meta.get("oid").is_none());
    assert_eq!(e.orders[0].id, live);
    e.finish(true);
    assert_eq!(e.log, original);
    assert!(replies.try_recv().is_err());
}

#[test]
fn history_marks_repeated_aliases_without_exposing_private_fields() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    let url = "https://youtu.be/dQw4w9WgXcQ";
    e.lib.add(&pid, vec![json!({"url":url})]);
    e.log = [
        json!({"id":1,"status":"played","url":url}),
        json!({"id":2,"status":"played","url":"https://example.test/other"}),
        json!({"id":3,"status":"refused","url":""}),
        json!({"id":4,"status":"pending","url":"https://youtube.com/watch?v=dQw4w9WgXcQ",
            "decision":"played","oid":"order","broadcaster_id":"channel","reward_id":"reward"}),
    ]
    .into();
    e.save_history();
    let saved = fs::read(dir.path().join("history.json")).unwrap();
    assert_eq!(saved, serde_json::to_vec(&e.log).unwrap());
    let history = e.history();
    let rows = history["items"].as_array().unwrap();
    let liked: Vec<_> = rows.iter().map(|r| r["liked"].as_bool().unwrap()).collect();
    assert_eq!(liked, [true, false, false, true]);
    for key in ["decision", "oid", "broadcaster_id", "reward_id"] {
        assert!(rows[0].get(key).is_none());
    }
    assert_eq!(e.pending_answers(), [("order".to_owned(), true)]);
    e.lib.remove(&pid, url);
    assert!(
        e.history()["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["liked"] == false)
    );
}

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
    for cmd in ["q_move", "remove", "play_now"] {
        let result = e.command(&json!({"cmd":cmd,"eid":a,"target":c})).unwrap();
        assert!(result["error"].is_string());
    }
    assert_eq!(e.current.as_ref().unwrap().id, a);
    assert_eq!(e.orders.len(), 3);
    assert!(replies.try_recv().is_err());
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
        e.enqueue_manual(track(4));
        generation = e.generation;
        id = enqueue(&mut e, 2);
        enqueue(&mut e, 3);
        assert!(
            e.immediate()
                .unwrap()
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
    assert_eq!(e.orders[1].meta, track(4));
    assert_eq!(e.immediate().unwrap().meta, track(3));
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
    let (background, manual, first, second) = {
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
        let manual = local(&mut e, Origin::Manual, format!("{base}/manual.wav"));
        let ids = (bg.id, manual.id, one.id, two.id);
        e.lib.add(&pid, vec![bg.meta.clone()]);
        e.select_entry(bg, 0.);
        e.command(&json!({"cmd":"pause"}));
        e.orders.extend([one, two, manual]);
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
    assert_eq!(app.inner.lock().snapshot()["priority_eid"], first);
    release.add_permits(1);
    wait(first).await;
    {
        let mut e = app.inner.lock();
        assert!(e.immediate().is_none() && e.orders.len() == 2 && e.resume.is_some());
        e.command(&json!({"cmd":"skip","eid":first}));
    }
    wait(second).await;
    {
        let mut e = app.inner.lock();
        assert!(e.immediate().is_none() && e.orders.len() == 1 && e.resume.is_some());
        e.command(&json!({"cmd":"skip","eid":second}));
    }
    wait(manual).await;
    worker.abort();
    server.abort();
}
