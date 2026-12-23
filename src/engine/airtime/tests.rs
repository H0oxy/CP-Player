use super::*;
use crate::App;

fn entry(e: &mut Engine, origin: Origin, title: &str, user: &str) -> Entry {
    e.entry(
        origin,
        json!({"title":title,"artist":"Ada","duration":180.,
        "thumbnail":"https://example.org/cover","url":format!("https://example.org/{title}")}),
        user.into(),
    )
}

#[test]
fn stream_history_plays_only_the_recorded_song_in_the_selected_session() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    e.s["music_sites"] = json!(["example.org"]);
    e.observe_broadcast(Some(11));
    for title in ["First", "Second"] {
        e.current = Some(entry(&mut e, Origin::Test, title, "Anna"));
        e.playback.airtime_block(false);
        e.finish_current(true);
    }
    let session = e.airtime_history()["sessions"][0]["id"].clone();
    e.observe_broadcast(Some(12));
    let mut play = json!({"cmd":"hist_play","instance":e.instance,"session":session,"index":2});
    assert!(e.command(&play).unwrap()["error"].is_string());
    assert!(e.current.is_none());
    play["index"] = json!(1);
    assert_eq!(e.command(&play), Some(json!({})));
    let song = e.current.as_ref().unwrap();
    assert_eq!(song.url(), "https://example.org/Second");
    assert!(song.user.is_empty() && !song.is_request());
    assert_eq!(e.history_track(&play).unwrap()["title"], "Second");
}

#[test]
fn live_music_counts_output_once_across_pause_seek_transition_and_signal_loss() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    e.current = Some(entry(&mut e, Origin::Manual, "One", ""));
    e.playback.airtime_block(false);
    e.observe_broadcast(None);
    e.observe_broadcast(Some(0));
    assert!(
        e.airtime_history()["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    e.observe_broadcast(Some(11));
    assert_eq!(e.airtime_history()["sessions"][0]["count"], 0);
    e.playback.airtime_block(false);
    e.interrupt(120.);
    e.observe_broadcast(Some(11));
    e.interrupt(3.);
    e.playback.airtime_block(false);
    e.observe_broadcast(Some(11));
    e.observe_broadcast(None);
    e.playback.airtime_block(false);
    e.observe_broadcast(Some(11));
    e.playback.airtime_block(false);
    e.finish_current(true);
    e.current = Some(entry(
        &mut e,
        Origin::Order("private-id".into()),
        "Two",
        "Anna",
    ));
    e.playback.airtime_block(false);
    e.observe_broadcast(Some(11));
    e.observe_broadcast(Some(0));
    e.playback.airtime_block(false);
    let list = e.airtime_history();
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1);
    let s = &list["sessions"][0];
    assert_eq!(s["count"], 2);
    assert!((s["seconds"].as_f64().unwrap() - 0.04).abs() < 1e-9);
    assert_eq!(s["requests"], 1);
    assert_eq!(s["donations"], 0);
    assert_eq!(s["top_user"], "Anna");
    assert_eq!(s["user_count"], 1);
    assert_eq!(s["artist"], "Ada");
    assert_eq!(s["artist_count"], 2);
    assert_eq!(s["top_tracks"][0]["title"], "One");
    assert!(s["tracks"].is_null());
    let id = string(s, "id");
    let tracks = e.airtime_tracks(id);
    assert!(!tracks.to_string().contains("private-id"));
    assert_eq!(tracks["tracks"][1]["user"], "Anna");
    assert_eq!(tracks["tracks"][1]["kind"], "order");
    assert!(e.airtime_tracks("absent")["error"].is_string());
    e.observe_broadcast(Some(12));
    e.observe_broadcast(Some(12));
    assert_eq!(e.airtime_history()["sessions"][0]["count"], 0);
}

#[tokio::test]
async fn restart_and_playlist_export_preserve_order_without_duplicating_songs_or_switching_music() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let id;
    let active;
    {
        let mut e = app.inner.lock();
        active = e.lib.active.clone();
        e.observe_broadcast(Some(123));
        id = string(&e.airtime_history()["sessions"][0], "id").to_owned();
        assert!(e.save_airtime(&id, "Mix")["error"].is_string());
        assert!(e.save_airtime("invalid", "Mix")["error"].is_string());
        for track in ["One", "Two", "One"] {
            e.current = Some(entry(&mut e, Origin::Playlist(active.clone()), track, ""));
            e.playback.airtime_block(false);
            e.finish_current(true);
        }
        let rev = e.lib.rev;
        let saved = e.save_airtime(&id, "Mix");
        assert_eq!(saved["added"], 2);
        assert_eq!(e.lib.rev, rev + 1);
        assert_eq!(
            e.airtime_history()["sessions"][0]["top_tracks"][0]["count"],
            2
        );
        assert_eq!(e.save_airtime(&id, "Other")["added"], 0);
        assert_eq!(e.lib.rev, rev + 1);
        assert_eq!(e.lib.active, active);
    }
    Engine::flush_airtime(&app.inner).await;
    assert!(!app.inner.lock().airtime.dirty);
    drop(app);
    let (reopened, _) = App::new(dir.path());
    {
        let mut e = reopened.inner.lock();
        e.observe_broadcast(Some(123));
        let donation = Origin::Donation(Donation {
            label: "private amount".into(),
            test: false,
        });
        e.current = Some(entry(&mut e, donation, "Three", "Anna"));
        e.playback.airtime_block(false);
        e.observe_broadcast(Some(123));
        let sessions = e.airtime_history()["sessions"].clone();
        assert_eq!(sessions.as_array().unwrap().len(), 1);
        assert_eq!(sessions[0]["id"], id);
        assert_eq!(sessions[0]["count"], 4);
        assert_eq!(sessions[0]["requests"], 1);
        assert_eq!(sessions[0]["donations"], 1);
        assert!(!e.airtime_tracks(&id).to_string().contains("private amount"));
        let saved = e.save_airtime(&id, "Other");
        assert_eq!(saved["added"], 1);
        let list = e.lib.get(string(&saved, "id")).unwrap();
        assert_eq!(list.name, "Mix");
        assert_eq!(list.tracks.len(), 3);
        assert_eq!(list.tracks[0]["title"], "One");
        assert_eq!(list.tracks[1]["title"], "Two");
        assert_eq!(list.tracks[2]["title"], "Three");
        assert!(list.tracks[2].get("user").is_none());
        assert_eq!(e.lib.active, active);
        e.observe_broadcast(Some(0));
        e.save_airtime_on_exit();
    }
    let old = Airtime::load(dir.path());
    assert!(old.sessions[0].ended.is_some());
}

#[test]
fn interrupted_writes_retry_but_damaged_history_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(FILE);
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    e.observe_broadcast(Some(123));
    e.current = Some(entry(&mut e, Origin::Manual, "One", ""));
    e.playback.airtime_block(false);
    std::fs::create_dir(&file).unwrap();
    e.save_airtime_on_exit();
    assert!(e.airtime_history()["error"].is_string());
    std::fs::remove_dir(&file).unwrap();
    e.save_airtime_on_exit();
    assert!(e.airtime_history()["error"].is_null());
    assert_eq!(Airtime::load(dir.path()).sessions.len(), 1);
    std::fs::write(&file, b"{").unwrap();
    let (second, _) = App::new(dir.path());
    let mut second = second.inner.lock();
    assert!(second.airtime_history()["error"].is_string());
    second.observe_broadcast(Some(124));
    second.save_airtime_on_exit();
    assert_eq!(std::fs::read(&file).unwrap(), b"{");
}

#[test]
fn checkpoints_and_retention_are_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let mut ledger = Airtime::default();
    let item = entry(&mut e, Origin::Manual, "One", "");
    ledger.observe(Some(1), 5, 0.);
    ledger.sample(Some(&item), 1., 6);
    ledger.dirty = false;
    ledger.sample(Some(&item), 2., 7);
    assert!(!ledger.dirty);
    ledger.sample(Some(&item), 31., 36);
    assert!(ledger.dirty);
    for id in 2..20 {
        ledger.observe(Some(id), 40 + id, 0.);
        ledger.sample(Some(&item), 0.01, 40 + id);
    }
    assert_eq!(ledger.sessions.len(), KEEP);
    assert_eq!(ledger.sessions[0].ticket, 19);
}

#[tokio::test]
async fn live_checkpoints_preserve_the_archive_and_never_resurrect_a_different_broadcast() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join(FILE);
    let live = dir.path().join(LIVE);
    let (app, _) = App::new(dir.path());
    {
        let mut e = app.inner.lock();
        e.observe_broadcast(Some(222));
        e.current = Some(entry(&mut e, Origin::Manual, "Alpha", ""));
        e.playback.airtime_block(false);
        e.finish_current(true);
    }
    Engine::flush_airtime(&app.inner).await;
    let before = std::fs::read(&archive).unwrap();
    {
        let mut e = app.inner.lock();
        e.current = Some(entry(&mut e, Origin::Manual, "Beta", ""));
        e.playback.airtime_block(false);
        e.observe_broadcast(Some(222));
    }
    Engine::flush_airtime(&app.inner).await;
    assert_eq!(before, std::fs::read(&archive).unwrap());
    assert!(live.is_file());
    drop(app);
    let (restored, _) = App::new(dir.path());
    {
        let mut e = restored.inner.lock();
        assert_eq!(e.airtime_history()["sessions"][0]["count"], 2);
        e.observe_broadcast(Some(333));
        assert_eq!(e.airtime_history()["sessions"][0]["count"], 0);
        assert!(e.airtime_history()["sessions"][1]["ended"].is_number());
    }
    Engine::flush_airtime(&restored.inner).await;
    let ledger = Airtime::load(dir.path());
    assert_eq!(ledger.sessions.len(), 2);
    assert_eq!(ledger.sessions[0].ticket, 333);
    assert_eq!(ledger.sessions[0].tracks.len(), 0);
    assert_eq!(ledger.sessions[1].tracks.len(), 2);
    assert!(ledger.sessions[1].ended.is_some());
}

#[test]
fn temporary_requeue_preserves_request_count_and_nonpayment_plays() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let first = entry(&mut e, Origin::Order("payment".into()), "One", "Arty");
    let test = entry(
        &mut e,
        Origin::Donation(Donation {
            label: "private".into(),
            test: true,
        }),
        "Test",
        "Tester",
    );
    let mut ledger = Airtime::default();
    ledger.observe(Some(1), 5, 0.);
    ledger.sample(Some(&first), 10., 15);
    ledger.clock = 0.;
    ledger.sample(Some(&test), 15., 30);
    ledger.clock = 0.;
    ledger.sample(Some(&first), 20., 50);
    e.airtime = ledger;
    let history = e.airtime_history();
    let summary = &history["sessions"][0];
    assert_eq!(summary["seconds"], 45.);
    assert_eq!(summary["count"], 2);
    assert_eq!(summary["requests"], 1);
    assert_eq!(summary["donations"], 0);
    assert_eq!(summary["top_user"], "Arty");
    assert_eq!(e.airtime.sessions[0].tracks[0].seconds, 30.);
    assert_eq!(e.airtime.sessions[0].tracks[1].kind, "test");
}

#[test]
fn wrapped_keeps_five_songs_ranked_by_plays_then_duration_and_first_appearance() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let mut e = app.inner.lock();
    let mut ledger = Airtime::default();
    ledger.observe(Some(1), 5, 0.);
    for (name, seconds) in [
        ("A", 1.),
        ("B", 5.),
        ("C", 2.),
        ("D", 9.),
        ("E", 15.),
        ("F", 1.),
        ("G", 2.),
        ("F", 1.),
    ] {
        let item = entry(&mut e, Origin::Manual, name, "");
        ledger.clock = 0.;
        ledger.sample(Some(&item), seconds, 6);
    }
    e.airtime = ledger;
    let hist = e.airtime_history();
    let top = hist["sessions"][0]["top_tracks"].as_array().unwrap();
    assert_eq!(
        top.iter().map(|t| string(t, "title")).collect::<Vec<_>>(),
        ["F", "E", "D", "B", "C"]
    );
}
