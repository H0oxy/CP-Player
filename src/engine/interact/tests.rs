use super::*;

#[test]
fn roulette_can_exclude_a_hundred_previous_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.create("Pool", false, "");
    e.lib.add(&pid, vec![track(1), track(101)]);
    e.s["interaction"] = json!({"roulette":{"playlist":pid,"avoid":100}});
    for i in 1..=100 {
        let item = e.entry(Origin::Manual, track(i), String::new());
        e.select_entry(item, 0.);
        e.finish_current(true);
    }
    assert_eq!(e.previous.len(), 100);
    assert_eq!(e.spin().unwrap(), string(&track(101), "url"));
}

fn track(i: u32) -> Value {
    json!({"url":format!("https://www.youtube.com/watch?v={i:011}"),"title":format!("Song {i}"),"duration":120})
}

#[test]
fn viewer_mutes_follow_twitch_ids_expire_and_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    {
        let mut e = app.inner.lock();
        let mut order = e.entry(Origin::Order("payment".into()), track(1), "Vera".into());
        order.requester_id = "viewer-100".into();
        e.record("played", &order, "");
        let row = e.history()["items"][0].clone();
        assert!(row.get("requester_id").is_none());
        e.moderate(&json!({"cmd":"user_ban","hid":row["id"],"minutes":10}))
            .unwrap();
    }
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    e.received("a", "New Name", "song");
    assert!(
        e.prepare_redemption("a", Some("viewer-100"), "reward", "song".into())
            .is_err()
    );
    e.received("b", "Vera", "song");
    assert!(
        e.prepare_redemption("b", Some("viewer-200"), "reward", "song".into())
            .is_ok()
    );
    e.s["request_bans"][0]["until"] = json!(now() - 1);
    assert!(e.interaction_view()["bans"].as_array().unwrap().is_empty());
    assert!(
        e.prepare_redemption("a", Some("viewer-100"), "reward", "song".into())
            .is_ok()
    );
}

#[test]
fn donations_are_scoped_by_service_and_a_manual_ban_is_global() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    let paid = |name: &str| {
        Origin::Donation(Donation {
            label: format!("{name} · 100 UAH"),
            test: false,
        })
    };
    let a = e.entry(paid("Donatello"), track(1), "Ana".into());
    let b = e.entry(paid("DonateX"), track(2), "aNa".into());
    e.record("played", &a, "");
    let id = e.log.back().unwrap()["id"].clone();
    e.moderate(&json!({"cmd":"user_ban","hid":id,"minutes":0}))
        .unwrap();
    assert!(e.check_viewer(&a).is_err());
    assert!(e.check_viewer(&b).is_ok());
    let key = e.interaction_view()["bans"][0]["key"].clone();
    e.moderate(&json!({"cmd":"user_unban","key":key})).unwrap();
    assert!(e.check_viewer(&a).is_ok());
    e.moderate(&json!({"cmd":"user_ban","name":"@ana","minutes":1}))
        .unwrap();
    assert!(e.check_viewer(&a).is_err());
    assert!(e.check_viewer(&b).is_err());
}

#[test]
fn late_block_rejects_pending_order_and_requests_refund() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    e.received("a", "Vera", "song");
    e.moderate(&json!({"cmd":"user_ban","name":"VERA","minutes":60}))
        .unwrap();
    e.commit_order("a".into(), "song".into(), Ok((track(1), None)));
    assert!(e.orders.is_empty());
    assert_eq!(replies.try_recv().unwrap(), ("a".to_owned(), false));
    assert!(replies.try_recv().is_err());
}

#[test]
fn roulette_uses_playlist_not_a_client_url_and_respects_blocks_and_queue() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.create("Pool", false, "");
    e.lib.add(&pid, vec![track(1), track(2), track(3)]);
    e.enqueue_manual(track(2));
    e.s["blacklist"] = json!([track(3)["url"]]);
    let mut c = json!({"enabled":false,"commands":[],"roulette":{"points":true,"donations":true,"playlist":pid,"avoid":4,"trigger":"!Spin","reward":"abc"}});
    e.save_interaction(&c).unwrap();
    e.received("oid", "listener", "ignored");
    assert_eq!(
        e.prepare_redemption("oid", None, "abc", "ignored".into())
            .unwrap()
            .0,
        track(1)["url"]
    );
    assert_eq!(
        e.prepare_redemption("oid", None, "another", "!spin".into())
            .unwrap()
            .0,
        "!spin"
    );
    c["roulette"]["reward"] = json!("");
    e.save_interaction(&c).unwrap();
    assert_eq!(
        e.prepare_redemption("oid", None, "another", "!SPIN".into())
            .unwrap()
            .0,
        track(1)["url"]
    );
    assert!(roulette_trigger(&e.s, " !spin ", "donations"));
    assert!(!roulette_trigger(&e.s, "!spin text", "donations"));
    c["roulette"]["access"] = json!("followers");
    c["roulette"]["follow_days"] = json!(7);
    e.save_interaction(&c).unwrap();
    assert_eq!(
        e.prepare_redemption("oid", Some("user"), "abc", "!spin".into())
            .unwrap()
            .1,
        Some(("user".into(), Audience::Followers(7)))
    );
    assert_eq!(
        e.prepare_redemption("oid", Some("user"), "abc", "normal".into())
            .unwrap()
            .1,
        None
    );
    c["commands"] = json!([{"on":true,"action":"skip","name":"!skip","access":"vip","reply":"","cooldown":10,"vote_percent":25,"vote_min":2}]);
    e.save_interaction(&c).unwrap();
    c["commands"][0]["vote_percent"] = json!(101);
    assert!(e.save_interaction(&c).is_err());
    c["commands"][0]["vote_percent"] = json!(25);
    c["commands"][0]["vote_min"] = json!(1);
    assert!(e.save_interaction(&c).is_err());
    e.lib.delete(&pid);
    assert!(e.spin().is_err());
}

#[test]
fn queue_eta_excludes_personal_music_and_tracks_order_change_pause_and_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    e.current = Some(e.entry(Origin::Playlist("x".into()), track(1), "".into()));
    e.position = 40.;
    let mut first = e.entry(Origin::Order("a".into()), track(2), "Alex".into());
    first.resume_at = 20.;
    let mut second = e.entry(Origin::Order("b".into()), track(3), "Lex".into());
    second.requester_id = "99".into();
    e.orders.extend([first, second]);
    e.enqueue_manual(track(4));
    let state = e.snapshot();
    assert_eq!(state["queue"][0]["eta"], 0.);
    assert_eq!(state["queue"][1]["eta"], 100.);
    assert!(state["personal_queue"][0].get("eta").is_none());
    e.s["orders_first"] = json!(false);
    assert_eq!(e.snapshot()["queue"][1]["eta"], 180.);
    assert_eq!(
        e.chat_response("when", "{position} {eta}", "renamed", "99")
            .unwrap(),
        "♫ 2 3:00"
    );
    e.paused = true;
    assert!(e.snapshot()["queue"][1]["eta"].is_null());
    e.paused = false;
    e.orders[0].meta["duration"] = Value::Null;
    assert!(e.snapshot()["queue"][1]["eta"].is_null());
    assert!(e.snapshot()["queue"][0]["eta"].is_number());
}
