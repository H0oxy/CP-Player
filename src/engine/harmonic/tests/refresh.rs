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
        {"id":"1","name":"Mix","tracks":tracks,"original_order":[2,0,1,3],"pos":1},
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
