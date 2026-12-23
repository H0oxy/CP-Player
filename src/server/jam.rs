use super::{SEARCH_TTL, Server, error, response, restarted, text};
use crate::{engine::Engine, i18n, music, store};
use axum::Json;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) struct Seed {
    page: String,
    title: String,
}

// OBS docks cannot reliably open a new browser tab. Only the player knows
// which page to open. Never pass a browser-supplied URL to the desktop.
fn track_page(e: &Engine, d: &Value) -> Option<(url::Url, String)> {
    let history;
    let track = if d["cmd"] == "hist_jam" {
        history = e.history_track(d)?;
        &history
    } else {
        e.current_track(d["eid"].as_u64()?)?
    };
    let url = url::Url::parse(text(&track["url"])).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| (url, text(&track["title"]).to_owned()))
}

pub(super) async fn from_track(server: &Server, d: &Value) -> Json<Value> {
    let (page, title, settings) = {
        let e = server.app.inner.lock();
        if d["instance"] != e.instance {
            return error(restarted());
        }
        let Some((url, title)) = track_page(&e, d) else {
            return error(i18n::text(
                "Трек сменился или ссылка недоступна",
                "The track changed or its link is unavailable.",
            ));
        };
        if d["cmd"] == "open_track" {
            crate::open_url(url.as_str());
            return response(json!({}));
        }
        let settings = Server::route(&e);
        match music::jam::seed(url.as_str(), &settings) {
            Ok(page) => (page, title, settings),
            Err(err) => return error(err),
        }
    };

    // Reopening a mix should not launch another extractor. A queued song
    // can still be saved to a playlist, so keep it in the search results.
    {
        let e = server.app.inner.lock();
        let searches = server.searches.lock();
        if let Some(hit) = searches.iter().find(|s| {
            s.jam.as_ref().is_some_and(|seed| seed.page == page)
                && s.settings == settings
                && s.created.elapsed() < SEARCH_TTL
        }) {
            let mut tracks = hit.tracks.clone();
            filter(&e, &mut tracks);
            if !tracks.is_empty() {
                return destinations(
                    &e,
                    response(json!({"instance":e.instance,"search_id":hit.id,"results":tracks})),
                );
            }
        }
    }
    let lookup = music::jam::related(&page, text(&settings["music_proxy"]));
    let mut tracks = match tokio::time::timeout(Duration::from_secs(32), lookup).await {
        Ok(Ok(tracks)) => tracks,
        Ok(Err(err)) => return error(err),
        Err(_) => {
            return error(i18n::text(
                "Поиск похожих треков занял слишком много времени",
                "Similar track search timed out.",
            ));
        }
    };
    let e = server.app.inner.lock();
    if Server::route(&e) != settings {
        return expired();
    }
    filter(&e, &mut tracks);
    if tracks.is_empty() {
        return error(i18n::text(
            "Новых похожих треков не найдено",
            "No new similar tracks found.",
        ));
    }
    destinations(
        &e,
        server.remember_search(e.instance, settings, tracks, Some(Seed { page, title })),
    )
}

fn destinations(e: &Engine, mut reply: Json<Value>) -> Json<Value> {
    // Return only playlist headers, even for libraries with thousands of songs.
    reply.0["playlists"] = Value::Array(
        e.lib
            .lists
            .iter()
            .map(|p| json!({"id": p.id, "name": p.name}))
            .collect(),
    );
    let queued = e.queued_keys();
    let present: Vec<_> = reply.0["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| text(&t["url"]))
        .filter(|url| queued.contains(&store::url_key(url)))
        .collect();
    reply.0["queued"] = json!(present);
    reply
}

fn filter(e: &Engine, tracks: &mut Vec<Value>) {
    let mut seen = std::collections::HashSet::new();
    let blacklist = store::Blacklist::new(&e.s);
    tracks.retain(|t| {
        let url = text(&t["url"]);
        music::allow(url, &e.s).is_ok()
            && blacklist.reason(t).is_none()
            && seen.insert(store::url_key(url))
    });
    tracks.truncate(music::jam::DISPLAY_LIMIT);
}

fn expired() -> Json<Value> {
    error(i18n::text(
        "Результат устарел. Повторите поиск",
        "This result expired. Search again.",
    ))
}

// A single request for the entire selection keeps display order and prevents
// two docks from adding the same song while the queue is changing.
pub(super) fn add(server: &Server, d: &Value) -> Json<Value> {
    let mut e = server.app.inner.lock();
    if d["instance"] != e.instance {
        return error(restarted());
    }
    let settings = Server::route(&e);
    let searches = server.searches.lock();
    let Some(search) = searches.iter().find(|s| {
        s.jam.is_some()
            && d["search_id"] == s.id
            && s.settings == settings
            && s.created.elapsed() < SEARCH_TTL
    }) else {
        return expired();
    };
    if d["cmd"] == "mix_start" {
        let mut tracks = search.tracks.clone();
        filter(&e, &mut tracks);
        if tracks.is_empty() {
            return expired();
        }
        let seed = search.jam.as_ref().unwrap();
        return response(e.start_mix(seed.page.clone(), seed.title.clone(), tracks));
    }
    let Some(urls) = d["urls"]
        .as_array()
        .filter(|u| !u.is_empty() && u.len() <= search.tracks.len())
    else {
        return expired();
    };
    if !urls
        .iter()
        .all(|url| search.tracks.iter().any(|t| t["url"] == *url))
    {
        return expired();
    }
    let selected: Vec<_> = search
        .tracks
        .iter()
        .filter(|t| urls.contains(&t["url"]))
        .cloned()
        .collect();
    drop(searches);
    if let Some(pid) = d.get("playlist_id") {
        let Some(pid) = pid.as_str().filter(|id| !id.is_empty()) else {
            return expired();
        };
        return save_to_playlist(&mut e, pid, selected);
    }
    let mut queued = e.queued_keys();
    let mut added = Vec::new();
    let mut skipped = Vec::new();
    let mut result = json!({});
    for track in selected {
        let url = text(&track["url"]).to_owned();
        if !queued.insert(store::url_key(&url)) {
            skipped.push(url);
            continue;
        }
        let item = e.enqueue_manual(track);
        if let Some(message) = item.get("error") {
            result["error"] = message.clone();
        } else {
            added.push(url);
        }
    }
    result["added"] = json!(added);
    result["skipped"] = json!(skipped);
    response(result)
}

fn save_to_playlist(e: &mut Engine, pid: &str, selected: Vec<Value>) -> Json<Value> {
    if let Some(message) = e.lib.save_error()
        && !e.lib.can_retry()
    {
        return error(message);
    }
    let Some(playlist) = e.lib.get(pid) else {
        return error(i18n::text(
            "Плейлист уже удалён",
            "This playlist was already deleted.",
        ));
    };
    let start = playlist.tracks.len();
    let blacklist = store::Blacklist::new(&e.s);
    let mut valid = Vec::new();
    let mut urls = Vec::new();
    let mut result = json!({});
    for track in selected {
        if let Some(reason) = blacklist.reason(&track) {
            result["error"] = json!(reason);
        } else {
            urls.push(track["url"].clone());
            valid.push(track);
        }
    }
    // Library::add deduplicates by recording and commits a batch in one write.
    if e.lib.add(pid, valid) > 0 {
        e.wake();
    }
    let appended = &e.lib.get(pid).unwrap().tracks[start..];
    let added: Vec<_> = appended.iter().map(|t| &t["url"]).collect();
    urls.retain(|url| !added.contains(&url));
    result["added"] = json!(added);
    result["skipped"] = json!(urls);
    if let Some(message) = e.lib.save_error() {
        result["error"] = json!(message);
    }
    response(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, server::command};
    use axum::extract::State;

    fn play(server: &Server, url: &str) -> Value {
        let mut e = server.app.inner.lock();
        e.enqueue_manual(json!({"title":"Seed","url":url}));
        let eid = e.snapshot()["personal_queue"][0]["eid"].clone();
        e.command(&json!({"cmd":"play_now", "eid":eid})).unwrap();
        json!({"instance":e.instance,"eid":eid,"cmd":"jam"})
    }

    #[tokio::test]
    async fn cover_uses_only_the_current_http_page_and_rejects_stale_clicks() {
        for url in [
            "https://youtu.be/abcdefghijk",
            "http://example.test/one",
            "file:///test",
            "https://user@host.invalid/name",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let server = Server::new(App::new(dir.path()).0);
            let mut d = play(&server, url);
            d["cmd"] = json!("open_track");
            d["url"] = json!("https://example.test/forged");
            let page = track_page(&server.app.inner.lock(), &d);
            if matches!(
                url,
                "https://youtu.be/abcdefghijk" | "http://example.test/one"
            ) {
                assert_eq!(page.unwrap().0.as_str(), url);
                d["eid"] = json!(999);
            } else {
                assert!(page.is_none());
            }
            assert_eq!(from_track(&server, &d).await.0["ok"], false);
            d["instance"] = Value::Null;
            assert_eq!(from_track(&server, &d).await.0["ok"], false);
        }
    }

    #[tokio::test]
    async fn history_controls_resolve_the_recorded_track_without_a_current_song() {
        let dir = tempfile::tempdir().unwrap();
        let page = "https://www.youtube.com/watch?v=0123456789a";
        store::write_json(
            &dir.path().join("history.json"),
            &json!([
                {"id":7,"status":"played","title":"Recorded","url":page},
                {"id":8,"status":"refused","url":""}
            ]),
        )
        .unwrap();
        let server = Server::new(App::new(dir.path()).0);
        let instance = server.app.inner.lock().instance;
        let send = async |data: Value| command(State(server.clone()), Json(data)).await.unwrap().0;
        for cmd in ["hist_play", "hist_jam"] {
            for (id, hid) in [
                (Some(instance), 8),
                (Some(instance), 99),
                (None, 7),
                (Some(instance.wrapping_add(1)), 7),
            ] {
                assert_eq!(
                    send(json!({"cmd":cmd,"instance":id,"hid":hid,"url":page})).await["ok"],
                    false
                );
            }
        }
        let mut action = json!({"cmd":"hist_jam","instance":instance,"hid":7,
            "url":"https://youtu.be/abcdefghijk","title":"Forged"});
        let (url, title) = track_page(&server.app.inner.lock(), &action).unwrap();
        assert_eq!(url.as_str(), page);
        assert_eq!(title, "Recorded");
        let cached = server
            .remember_search(
                instance,
                server.import_settings(),
                vec![json!({"title":"Related","url":"https://soundcloud.com/test/related"})],
                Some(Seed {
                    page: page.into(),
                    title,
                }),
            )
            .0;
        let jam = send(action.clone()).await;
        assert_eq!(jam["search_id"], cached["search_id"]);
        assert!(server.app.inner.lock().snapshot()["now"].is_null());
        let start = json!({"cmd":"mix_start","instance":instance,"search_id":jam["search_id"]});
        assert_eq!(send(start).await["ok"], true);
        assert_eq!(
            server.app.inner.lock().snapshot()["mix"]["title"],
            "Recorded"
        );
        action["cmd"] = json!("hist_play");
        server.app.inner.lock().s["blacklist"] = json!(["https://youtu.be/0123456789a"]);
        assert_eq!(send(action.clone()).await["ok"], false);
        server.app.inner.lock().s["blacklist"] = json!([]);
        server.app.inner.lock().s["music_sites"] = json!(["soundcloud.com"]);
        assert_eq!(send(action.clone()).await["ok"], false);
        server.app.inner.lock().s["music_sites"] = json!(["youtube.com"]);
        assert_eq!(send(action).await["ok"], true);
        assert_eq!(server.app.inner.lock().snapshot()["now"]["url"], page);
    }

    #[tokio::test]
    async fn fifty_songs_can_be_saved_without_queueing_or_changing_the_active_playlist() {
        let dir = tempfile::tempdir().unwrap();
        let (app, mut replies) = App::new(dir.path());
        let server = Server::new(app.clone());
        let page = "https://www.youtube.com/watch?v=abcdefghijk";
        let request = play(&server, page);
        let (instance, old, pid, rev) = {
            let mut e = app.inner.lock();
            let pid = e.lib.create("Chill", false, "");
            (e.instance, e.lib.active.clone(), pid, e.lib.rev)
        };
        let mut list: Vec<_> = (0..80).map(|id| json!({"title":format!("Song {id}"),"url":format!("https://soundcloud.com/test/song-{id}")})).collect();
        filter(&app.inner.lock(), &mut list);
        assert_eq!(list.len(), 50);
        let result = server
            .remember_search(
                instance,
                server.import_settings(),
                list.clone(),
                Some(Seed {
                    page: page.into(),
                    title: "Seed".into(),
                }),
            )
            .0;
        let hit = from_track(&server, &request).await.0;
        assert_eq!(hit["playlists"][1], json!({"id":pid,"name":"Chill"}));
        assert_eq!(hit["results"].as_array().unwrap().len(), 50);
        let mut data = json!({"cmd":"jam_add","instance":instance,"search_id":result["search_id"],
            "playlist_id":pid,"urls":list.iter().rev().map(|t| &t["url"]).collect::<Vec<_>>()});
        let saved = add(&server, &data).0;
        assert_eq!(saved["ok"], true);
        assert_eq!(saved["added"].as_array().unwrap().len(), 50);
        assert_eq!(add(&server, &data).0["skipped"], saved["added"]);
        let disk = store::Library::load(dir.path());
        assert_eq!(disk.active, old);
        assert_eq!(disk.get(&pid).unwrap().tracks.as_ref(), &list);
        assert_eq!(app.inner.lock().lib.rev, rev + 1);
        assert_eq!(app.inner.lock().snapshot()["personal_queue"], json!([]));
        app.inner.lock().lib.delete(&pid);
        assert_eq!(add(&server, &data).0["ok"], false);
        data["playlist_id"] = Value::Null;
        assert_eq!(add(&server, &data).0["ok"], false);
        assert_eq!(app.inner.lock().snapshot()["personal_queue"], json!([]));
        data["playlist_id"] = json!(old);
        app.inner.lock().s["blacklist"] = json!([list[0]["url"]]);
        let blocked = add(&server, &data).0;
        assert_eq!(blocked["ok"], false);
        assert_eq!(blocked["added"].as_array().unwrap().len(), 49);
        app.inner.lock().s["blacklist"] = json!([]);
        data.as_object_mut().unwrap().remove("playlist_id");
        let rev = app.inner.lock().lib.rev;
        assert_eq!(add(&server, &data).0["added"], saved["added"]);
        let e = app.inner.lock();
        assert_eq!(e.lib.rev, rev);
        let state = e.snapshot();
        assert_eq!(state["queue"], json!([]));
        assert_eq!(state["personal_queue"].as_array().unwrap().len(), 50);
        assert_eq!(state["now"]["url"], page);
        assert_eq!(e.order_count(), 0);
        assert!(replies.try_recv().is_err());
    }

    #[tokio::test]
    async fn jam_reuses_public_results_and_revalidates_the_batch_in_display_order() {
        let dir = tempfile::tempdir().unwrap();
        let (app, mut replies) = App::new(dir.path());
        let server = Server::new(app.clone());
        let page = "https://www.youtube.com/watch?v=abcdefghijk";
        let d = play(&server, page);
        let list = ["One", "Two", "Three", "Four"].map(
            |title| json!({"url":format!("https://soundcloud.com/test/{title}"), "title":title}),
        );
        let instance = app.inner.lock().instance;
        let search = server
            .remember_search(
                instance,
                server.import_settings(),
                list.to_vec(),
                Some(Seed {
                    page: page.into(),
                    title: "Seed".into(),
                }),
            )
            .0;
        let id = &search["search_id"];
        let send = async |data: Value| command(State(server.clone()), Json(data)).await.unwrap().0;
        let select =
            |urls: Value| json!({"cmd":"jam_add","instance":instance,"search_id":id,"urls":urls});
        assert_eq!(send(d.clone()).await["results"], json!(list));
        assert_eq!(
            send(select(json!([list[0]["url"], "https://other.invalid"]))).await["ok"],
            false
        );
        assert!(
            app.inner.lock().snapshot()["personal_queue"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let one = select(json!([list[1]["url"]]));
        assert_eq!(send(one.clone()).await["added"], json!([list[1]["url"]]));
        app.inner.lock().s["blacklist"] = json!(["Three"]);
        let hit = send(d).await;
        assert_eq!(hit["search_id"], *id);
        assert_eq!(hit["results"], json!([list[0], list[1], list[3]]));
        assert_eq!(hit["queued"], json!([list[1]["url"]]));
        let mut batch = select(json!([
            list[3]["url"],
            list[2]["url"],
            list[1]["url"],
            list[0]["url"]
        ]));
        batch["title"] = json!("Forged");
        let result = send(batch).await;
        assert_eq!(result["ok"], false);
        assert_eq!(result["added"], json!([list[0]["url"], list[3]["url"]]));
        assert_eq!(result["skipped"], json!([list[1]["url"]]));
        let snapshot = app.inner.lock().snapshot();
        assert_eq!(snapshot["queue"], json!([]));
        let queue = snapshot["personal_queue"].as_array().unwrap();
        assert_eq!(
            queue.iter().map(|t| text(&t["title"])).collect::<Vec<_>>(),
            ["Two", "One", "Four"]
        );
        assert!(queue.iter().all(|t| t["kind"] == "manual"));
        assert_eq!(snapshot["now"]["url"], page);
        assert!(replies.try_recv().is_err());
        let sites = server.import_settings()["music_sites"].clone();
        app.inner.lock().s["music_sites"] = json!(["youtube.com"]);
        assert_eq!(send(one.clone()).await["ok"], false);
        app.inner.lock().s["music_sites"] = sites;
        server.searches.lock()[0].created -= SEARCH_TTL;
        assert_eq!(send(one).await["ok"], false);
    }
}
