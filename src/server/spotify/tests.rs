use super::*;
use crate::App;
use api::Song;

const ID: &str = "4cOdK2wGLETKBW3PvgPWqT";
const VIDEO: &str = "https://www.youtube.com/watch?v=abcdefghijk";

fn song(name: &str) -> Song {
    Song {
        id: ID.into(),
        artists: vec!["Валерий Меладзе".into()],
        title: name.into(),
        seconds: 216.3,
    }
}

fn hit(title: &str, artist: &str, duration: usize) -> Value {
    json!({"title":title,"artist":artist,"duration":duration,"url":VIDEO})
}

#[test]
fn shared_links_and_uris_resolve_to_fixed_catalog_ids_only() {
    assert_eq!(
        short_link("https://spotify.link/az98x?si=secret").as_deref(),
        Some("https://spotify.link/az98x")
    );
    assert!(short_link("https://spoti.fi.example.org/abc").is_none());
    assert!(short_link("https://spotify.link/abc/def").is_none());
    assert!(short_link("https://fake@spoti.fi/abc").is_none());
    assert_eq!(
        source(&format!("https://open.spotify.com/user/old/playlist/{ID}"))
            .unwrap()
            .1,
        ID
    );
    for kind in ["track", "playlist", "album"] {
        for input in [
            format!("spotify:{kind}:{ID}"),
            format!("https://open.spotify.com/intl-ru/{kind}/{ID}?si=secret#share"),
            format!("https://open.spotify.com/{kind}/{ID}/"),
            format!("https://open.spotify.com/embed/{kind}/{ID}?utm_source=generator"),
        ] {
            assert_eq!(source(&input), Some((kind.to_string(), ID.to_string())));
        }
    }
    for input in [
        format!("https://open.spotify.com.evil.example/track/{ID}"),
        format!("https://spoof@open.spotify.com/track/{ID}"),
        format!("https://open.spotify.com:9000/track/{ID}"),
        format!("https://open.spotify.com/artist/{ID}"),
        format!("https://open.spotify.com/playlist/{ID}/track/{ID}"),
        format!("https://open.spotify.com/playlist/{ID}%2F"),
        format!("spotify:track:{ID}:extra"),
        "https://spotify.link/secret".into(),
        "spotify:track:abc".into(),
    ] {
        assert!(source(&input).is_none());
    }
}

#[test]
fn matching_prefers_the_release_and_avoids_covers_edits_and_wrong_titles() {
    let route = json!({"music_sites":["youtube.com","youtu.be"]});
    let wanted = song("Магдалина");
    let best = |hits| matching::best(&wanted, hits, &route);
    let release = hit("Магдалина", "Валерий Меладзе - Topic", 216);
    let video = hit(
        "Валерий Меладзе — Магдалина (Официальный клип)",
        "Music",
        219,
    );
    let bad = vec![
        hit("Магдалина", "Other singer", 216),
        hit("Магдалина", "Валерий Меладзе", 152),
        hit("Магдалина", "Валерий Меладзе", 0),
        hit("Магдалина 2", "Валерий Меладзе", 216),
        hit("Магдалинария", "Валерий Меладзе", 216),
        hit("Валерий Меладзе - Магдалина (cover)", "Radio", 216),
        hit("Магдалина (Remix)", "Валерий Меладзе - Topic", 216),
        hit("Магдалина (Live)", "Валерий Меладзе - Topic", 216),
        hit("Магдалина (slowed + reverb)", "Валерий Меладзе", 216),
        hit("Валерий Меладзе - Магдалина | Тональность -2", "Music", 216),
    ];
    assert!(best(bad).is_none());
    assert_eq!(best(vec![video.clone()]), Some(video.clone()));
    assert_eq!(best(vec![video, release.clone()]), Some(release.clone()));
    assert!(matching::best(&song("Магдалина (Live)"), vec![release.clone()], &route).is_none());
    assert!(matching::best(&wanted, vec![release.clone()], &json!({"music_sites":[]})).is_none());
    let mut invalid = release;
    invalid["url"] = json!("https://www.youtube.com.evil.test/watch?v=abcdefghijk");
    assert!(best(vec![invalid]).is_none());
}

#[test]
fn matching_credits_featured_artists_and_verifies_a_separate_artist() {
    let route = json!({"music_sites":["youtube.com"]});
    let mut wanted = song("Ёлки (feat. Guest)");
    wanted.artists.push("Guest".into());
    let original = hit("Елки", "Валерий Меладзе - Topic", 216);
    assert_eq!(
        matching::best(&wanted, vec![original.clone()], &route),
        Some(original)
    );
    wanted.title = "Every Time".into();
    wanted.seconds = 92.;
    wanted.artists = vec!["LAZZY2WICE".into()];
    let official = hit("Every Time", "LAZZY2WICE", 92);
    assert_eq!(
        matching::best(&wanted, vec![official.clone()], &route),
        Some(official)
    );
    wanted.artists = vec!["Every".into()];
    assert!(matching::best(&wanted, vec![hit("Every Time", "Other", 92)], &route).is_none());
}

#[tokio::test]
async fn stale_panels_disabled_sources_and_invalid_targets_fail_without_network() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let server = Server::new(app);
    let instance = server.app.inner.lock().instance;
    let url = format!("spotify:playlist:{ID}");
    for data in [
        json!({"instance":instance.wrapping_add(1),"cmd":"spotify_status"}),
        json!({"instance":instance,"cmd":"spotify_import","url":url,"queue":true}),
        json!({"instance":instance,"cmd":"spotify_import","url":url,"id":"deleted"}),
        json!({"instance":instance,"cmd":"spotify_import","url":"https://unrelated.example"}),
        json!({"instance":instance,"cmd":"spotify_open","id":"../../other"}),
    ] {
        assert_eq!(command(&server, &data).await.0["ok"], false);
    }
    server.app.inner.lock().s["music_sites"] = json!([]);
    let data = json!({"instance":instance,"cmd":"spotify_search","q":"a"});
    assert_eq!(command(&server, &data).await.0, enable_youtube().0);
    assert!(server.spotify.jobs.lock().is_empty());
}

#[test]
fn playlist_commit_rechecks_sources_destination_and_blocks_in_match_order() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let server = Server::new(app);
    let pid = server.app.inner.lock().lib.active.clone();
    let route = server.import_settings();
    let a = hit("One", "Test", 55);
    let mut b = hit("Two", "Test", 99);
    b["url"] = json!("https://www.youtube.com/watch?v=123456789ab");
    let url = format!("https://open.spotify.com/playlist/{ID}");
    let save = |target, rows| commit(&server, Some(target), &url, &route, "My music", rows, true).0;
    assert_eq!(save("deleted", vec![a.clone()])["ok"], false);
    server.app.inner.lock().s["music_proxy"] = json!("http://127.0.0.1:11111");
    assert_eq!(save(&pid, vec![a.clone()])["ok"], false);
    server.app.inner.lock().s["music_proxy"] = route["music_proxy"].clone();
    server.app.inner.lock().s["blacklist"] = json!(["Two"]);
    let result = save(&pid, vec![b, a.clone(), a.clone()]);
    assert_eq!(result["banned"], 1);
    assert_eq!(result["added"], 1);
    let e = server.app.inner.lock();
    let list = e.lib.get(&pid).unwrap();
    assert_eq!(list.source, url);
    assert_eq!(list.name, "My music");
    assert_eq!(list.tracks.as_slice(), [a]);
}

#[tokio::test]
async fn progress_recovers_after_reload_and_cancel_excludes_late_writes() {
    let state = State::default();
    let task = tokio::spawn(std::future::pending::<()>());
    state.jobs.lock().push_back(Job {
        key: "job1".into(),
        pid: Some("p".into()),
        total: 8,
        processed: 5,
        matched: 4,
        result: None,
        task: task.abort_handle(),
    });
    let current = state.progress(&json!({"cmd":"spotify_progress"})).0;
    assert_eq!(current["job"], "job1");
    assert_eq!(current["skipped"], 1);
    assert_eq!(current["id"], "p");
    assert_eq!(
        state
            .progress(&json!({"cmd":"spotify_cancel","job":"stale"}))
            .0["ok"],
        false
    );
    let stopped = state
        .progress(&json!({"cmd":"spotify_cancel","job":"job1"}))
        .0;
    assert_eq!(stopped["done"], true);
    assert_eq!(stopped["result"]["ok"], false);
    state.update("job1", |_| panic!("late import after cancellation"));
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(
        state.progress(&json!({"cmd":"spotify_progress"})).0["job"],
        ""
    );
}
