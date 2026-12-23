use super::*;

fn legacy_library(dir: &std::path::Path) {
    // Current order A C B X. The original order was C B A X.
    let row = |id: &str, tempo: u32| {
        json!({
            "url":format!("https://example.test/{id}"),"title":id,"duration":120,
            "mix_bpm":tempo,"mix_key":"8A","mix_intro":0.2,"mix_outro":0.2
        })
    };
    let unknown = json!({"url":"https://example.test/x","title":"X"});
    let tracks = json!([row("A", 120), row("C", 171), row("B", 160), unknown]);
    let lib = json!({"active":"1","lists":[
        {"id":"1","name":"Mix","tracks":tracks,"original_order":[2,0,1,3],"pos":1,"mix_version":3},
        {"id":"2","name":"Plain","tracks":tracks},
        {"id":"3","name":"Unmeasured","tracks":[unknown,{}],"original_order":[1,0]}
    ]});
    std::fs::write(dir.join("playlists.json"), lib.to_string()).unwrap();
}

fn titles(lib: &Library, pid: &str) -> String {
    lib.get(pid)
        .unwrap()
        .tracks
        .iter()
        .map(|t| string(t, "title"))
        .collect()
}

#[tokio::test]
async fn upgrade_uses_saved_measurements_once_and_keeps_original_slots() {
    let dir = tempfile::tempdir().unwrap();
    legacy_library(dir.path());
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    {
        let e = inner.lock();
        assert!(e.lib.get("1").unwrap().needs_mix_refresh());
        let mut profile = Profile::stored(&e.lib.get("1").unwrap().tracks[2]).unwrap();
        profile.bpm = Some(120);
        e.profiles
            .insert(&url_key("https://example.test/B"), 120., profile);
    }
    Engine::refresh_smart_mixes(inner.clone()).await;
    Library::flush_pending(inner).await;
    let mut lib = Library::load(dir.path());
    assert_eq!(titles(&lib, "1"), "ABCX");
    assert_eq!(lib.get("1").unwrap().tracks[1]["mix_bpm"], 120);
    assert_eq!(lib.get("1").unwrap().pos, 2);
    assert_eq!(titles(&lib, "2"), "ACBX");
    assert!(!lib.get("2").unwrap().smart_mix());
    assert!(lib.get("3").unwrap().needs_mix_refresh());
    let mixed = lib.get("1").unwrap();
    assert!(!mixed.needs_mix_refresh());
    assert!(json!(mixed).get("mix_version").is_none());
    let (reopened, _) = crate::App::new(dir.path());
    let rev = reopened.inner.lock().lib.rev;
    Engine::refresh_smart_mixes(reopened.inner.clone()).await;
    assert_eq!(reopened.inner.lock().lib.rev, rev);
    lib.restore_order("1", "");
    assert_eq!(titles(&lib, "1"), "CBAX");
    assert_eq!(lib.get("1").unwrap().pos, 0);
}

#[tokio::test]
async fn upgrade_and_toggle_break_ties_by_the_same_original_slots() {
    let dir = tempfile::tempdir().unwrap();
    let tracks: Vec<_> = ["A", "C", "B", "Y", "X"]
        .into_iter()
        .map(|id| {
            let mut row = json!({"url":format!("https://example.test/{id}"),"title":id});
            if !matches!(id, "X" | "Y") {
                row["mix_bpm"] = json!(120);
                row["mix_intro"] = json!(0.1);
            }
            row
        })
        .collect();
    let lib = json!({"active":"1","lists":[{"id":"1","name":"Mix","tracks":tracks,
        "original_order":[0,2,1,4,3],"mix_version":2}]});
    std::fs::write(dir.path().join("playlists.json"), lib.to_string()).unwrap();
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    Engine::refresh_smart_mixes(inner.clone()).await;
    let upgraded = titles(&inner.lock().lib, "1");
    {
        let mut e = inner.lock();
        e.harmonic_off("1");
        assert_eq!(titles(&e.lib, "1"), "ABCXY");
        assert_eq!(e.harmonic_start(inner.clone(), "1")["processed"], 5);
    }
    assert_eq!(finished(inner).await["state"], "done");
    assert_eq!(upgraded, titles(&inner.lock().lib, "1"));
}

#[tokio::test]
async fn reopening_an_enabled_mix_preserves_completion_across_an_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    legacy_library(dir.path());
    for _ in 0..2 {
        let (app, _) = crate::App::new(dir.path());
        let inner = &app.inner;
        Engine::refresh_smart_mixes(inner.clone()).await;
        {
            let mut e = inner.lock();
            e.harmonic_off("1");
            assert_eq!(titles(&e.lib, "1"), "CBAX");
            let job = e.harmonic_start(inner.clone(), "1");
            // X had no measurement. A toggle must only arrange the saved rows.
            assert_eq!(job["processed"], 4);
            assert!(job["eta_seconds"].is_null());
        }
        assert_eq!(finished(inner).await["analyzed"], 3);
    }
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    e.s["music_sites"] = json!(["different.invalid"]);
    e.harmonic_off("1");
    let job = e.harmonic_start(app.inner.clone(), "1");
    assert_eq!(job["processed"], 0);
    e.stop_harmonic();
}

#[tokio::test]
async fn reopening_checks_new_durations_but_ignores_title_edits() {
    for (meta, expected) in [(json!({"title":"Known"}), 4), (json!({"duration":123}), 0)] {
        let dir = tempfile::tempdir().unwrap();
        legacy_library(dir.path());
        {
            let (app, _) = crate::App::new(dir.path());
            app.inner
                .lock()
                .lib
                .update_tracks("1", vec![(3, "https://example.test/x".into(), meta)]);
            Library::flush_pending(&app.inner).await;
        }
        let (app, _) = crate::App::new(dir.path());
        let mut e = app.inner.lock();
        e.harmonic_off("1");
        let job = e.harmonic_start(app.inner.clone(), "1");
        assert_eq!(job["processed"], expected);
        e.stop_harmonic();
    }
}

#[tokio::test]
async fn reopening_a_mix_with_an_added_song_still_checks_missing_rows() {
    let dir = tempfile::tempdir().unwrap();
    legacy_library(dir.path());
    {
        let (app, _) = crate::App::new(dir.path());
        let mut e = app.inner.lock();
        e.lib
            .add("1", vec![json!({"url":"https://example.test/added"})]);
    }
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    Engine::refresh_smart_mixes(inner.clone()).await;
    Library::flush_pending(inner).await;
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    e.harmonic_off("1");
    let job = e.harmonic_start(app.inner.clone(), "1");
    assert_eq!(job["total"], 5);
    assert_eq!(job["processed"], 0);
    e.stop_harmonic();
}

#[tokio::test]
async fn reopening_a_saved_only_mix_does_not_skip_unvisited_rows() {
    let dir = tempfile::tempdir().unwrap();
    legacy_library(dir.path());
    {
        let (app, _) = crate::App::new(dir.path());
        let inner = &app.inner;
        // The scanner already belongs to list 3. List 2 can be ordered
        // immediately, but its last row has never been checked.
        inner.lock().harmonic_off("3");
        let scan = inner.lock().harmonic_start(inner.clone(), "3");
        assert_eq!(scan["processed"], 0);
        assert_eq!(Engine::harmonic_enable(inner, "2").await["state"], "done");
        inner.lock().stop_harmonic();
        Library::flush_pending(inner).await;
    }
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    let list = e.lib.get("2").unwrap();
    assert!(list.smart_mix());
    assert!(json!(list).get("mix_pending").is_none());
    e.harmonic_off("2");
    let job = e.harmonic_start(app.inner.clone(), "2");
    assert_eq!(job["processed"], 0);
    e.stop_harmonic();
}

#[tokio::test]
async fn upgrade_keeps_metadata_arriving_while_sorting() {
    let dir = tempfile::tempdir().unwrap();
    legacy_library(dir.path());
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    let url = "https://example.test/B";
    {
        let mut e = inner.lock();
        let row = &mut Arc::make_mut(&mut e.lib.lists[0].tracks)[2];
        row["duration"] = json!(0);
        let mut profile = Profile::stored(row).unwrap();
        profile.bpm = Some(120);
        e.profiles.insert(&url_key(url), 120., profile);
    }
    tokio::join!(
        biased;
        Engine::refresh_smart_mixes(inner.clone()),
        async {
            inner.lock().lib.update_tracks(
                "1",
                vec![(2, url.into(), json!({"duration":120,"artist":"Band"}))],
            );
        }
    );
    Library::flush_pending(inner).await;
    let lib = Library::load(dir.path());
    let list = lib.get("1").unwrap();
    assert!(!list.needs_mix_refresh());
    assert_eq!(list.tracks[1]["url"], url);
    assert_eq!(list.tracks[1]["artist"], "Band");
    assert_eq!(list.tracks[1]["duration"], 120);
    assert_eq!(list.tracks[1]["mix_bpm"], 120);
}

#[tokio::test]
async fn upgrade_follows_the_playing_track_and_preserves_viewer_requests() {
    let dir = tempfile::tempdir().unwrap();
    legacy_library(dir.path());
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    let current = {
        let mut e = inner.lock();
        e.take_next();
        let item = e.entry(
            Origin::Order("payment".into()),
            json!({"url":"https://example.test/viewer"}),
            "Listener".into(),
        );
        e.orders.push_back(item);
        let playing = e.current.as_ref().unwrap();
        assert_eq!(playing.url(), "https://example.test/C");
        playing.id
    };
    Engine::refresh_smart_mixes(inner.clone()).await;
    let mut e = inner.lock();
    assert_eq!(e.current.as_ref().unwrap().id, current);
    assert_eq!(e.orders.len(), 1);
    assert_eq!(e.orders[0].user, "Listener");
    let list = e.lib.get("1").unwrap();
    assert_eq!(list.tracks[list.pos - 1]["title"], "C");
    e.harmonic_off("1");
    assert_eq!(titles(&e.lib, "1"), "CBAX");
    assert_eq!(e.lib.get("1").unwrap().pos, 1);
}

#[tokio::test]
async fn ranking_upgrade_preserves_imported_pairs_even_with_usable_local_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let mut tracks: Vec<_> = [120, 175, 120]
        .into_iter()
        .enumerate()
        .map(|(i, bpm)| {
            json!({
                "title":(["A","B","C"][i]), "url":format!("https://example.test/{i}"),
                "mix_bpm":bpm,"mix_intro":0.1,
                "spotify_mix":{"id":i.to_string(),"slot":i,"ms":180000}
            })
        })
        .collect();
    tracks[0]["spotify_mix"]["next"] = json!({"to":"1","a":170000,"b":4000,
        "overlap":5000,"speed_a":1.0,"speed_b":1.0,"sync":true,"custom":false});
    let lib = json!({"active":"1","lists":[{"id":"1","name":"Imported",
        "tracks":tracks,"original_order":[2,0,1],"mix_version":4}]});
    std::fs::write(dir.path().join("playlists.json"), lib.to_string()).unwrap();
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    assert!(inner.lock().lib.get("1").unwrap().needs_mix_refresh());
    Engine::refresh_smart_mixes(inner.clone()).await;
    Library::flush_pending(inner).await;
    let mut lib = Library::load(dir.path());
    assert_eq!(titles(&lib, "1"), "ABC");
    assert!(!lib.get("1").unwrap().needs_mix_refresh());
    lib.restore_order("1", "");
    assert_eq!(titles(&lib, "1"), "BCA");
}
