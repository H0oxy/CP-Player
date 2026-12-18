use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Query, Request, State},
    http::{Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio_util::io::ReaderStream;

use crate::{App, audio, engine::Engine, music, store};

#[derive(Clone)]
struct Server {
    app: App,
    save_scheduled: Arc<AtomicBool>,
}

impl Server {
    // Slider events are frequent; shutdown also flushes the latest settings.
    fn save_soon(&self) {
        if self.save_scheduled.swap(true, Ordering::Relaxed) {
            return;
        }
        let server = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let mut e = server.app.inner.lock();
            server.save_scheduled.store(false, Ordering::Relaxed);
            e.save_settings();
        });
    }
}

pub fn router(app: App) -> Router {
    let port = app.inner.lock().s["port"].as_u64().unwrap_or(8735);
    Router::new()
        .route("/", get(async || Redirect::temporary("/panel")))
        .route(
            "/panel",
            get(async || Html(include_str!("../web/panel.html"))),
        )
        .route(
            "/icon.png",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "image/png")],
                    include_bytes!("../web/icon.png").as_slice(),
                )
            }),
        )
        .route(
            "/widget",
            get(async || Html(include_str!("../web/widget.html"))),
        )
        .route("/api/state", get(state))
        .route("/api/levels", get(levels))
        .route("/api/library", get(library))
        .route("/api/twitch", get(twitch))
        .route("/api/history", get(history))
        .route("/api/settings", get(get_settings).post(post_settings))
        .route("/api/cmd", post(command))
        .route("/clip", get(clip))
        .layer(middleware::from_fn_with_state(port, guard))
        .with_state(Server {
            app,
            save_scheduled: Arc::default(),
        })
}

async fn guard(State(port): State<u64>, req: Request, next: Next) -> Result<Response, StatusCode> {
    let h = req.headers();
    let local =
        |host: &str| host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}");
    if !h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(local)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if req.method() != Method::GET {
        let valid_origin = h.get_all(header::ORIGIN).iter().all(|v| {
            v.to_str()
                .ok()
                .and_then(|s| s.strip_prefix("http://"))
                .is_some_and(local)
        });
        if !valid_origin || !h.get("X-CP-Player").is_some_and(|v| v == "1") {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let mut res = next.run(req).await;
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    Ok(res)
}

async fn state(State(server): State<Server>) -> Json<Value> {
    let mut state = {
        let e = server.app.inner.lock();
        let mut state = e.snapshot();
        state["library_error"] = json!(e.lib.save_error());
        state["library_retry"] = json!(e.lib.can_retry());
        state
    };
    state["twitch"] = server.app.twitch.presence();
    Json(state)
}

async fn levels(State(server): State<Server>) -> Json<Vec<f32>> {
    Json(server.app.inner.lock().levels())
}

async fn history(State(server): State<Server>) -> Json<Value> {
    Json(server.app.inner.lock().history())
}

async fn twitch(State(server): State<Server>) -> Json<Value> {
    Json(server.app.twitch.state())
}

async fn library(State(server): State<Server>) -> Json<Value> {
    let e = server.app.inner.lock();
    Json(json!({
        "rev":e.lib.rev, "active":e.lib.active, "lists":e.lib.lists,
        "blacklist":e.s["blacklist"]
    }))
}

async fn get_settings(State(server): State<Server>) -> Json<Value> {
    let devices = tokio::task::spawn_blocking(audio::devices)
        .await
        .unwrap_or_default();
    let e = server.app.inner.lock();
    let base = format!("http://127.0.0.1:{}", e.s["port"]);
    let mut out = json!({
        "devices":devices,"panel_url":format!("{base}/panel"),"widget_url":format!("{base}/widget")
    });
    for k in [
        "client_id",
        "music_min_views",
        "music_min_likes",
        "music_max_minutes",
        "music_sites",
        "music_proxy",
        "device_self",
        "device_stream",
        "orders_first",
        "normalize",
    ] {
        out[k] = e.s[k].clone();
    }
    Json(out)
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn clean(v: &Value) -> String {
    text(v)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect()
}

fn response(mut value: Value) -> Json<Value> {
    if !value.is_object() {
        value = json!({});
    }
    value["ok"] = json!(value.get("error").is_none());
    Json(value)
}

fn error(message: impl ToString) -> Json<Value> {
    response(json!({"error":message.to_string()}))
}

type Reply = Result<Json<Value>, StatusCode>;

fn update_settings(e: &mut Engine, apply: impl FnOnce(&mut Value)) -> Json<Value> {
    let old = e.s.clone();
    apply(&mut e.s);
    if let Err(err) = e.try_save_settings() {
        e.s = old;
        return error(format!("{err:#}"));
    }
    response(json!({}))
}

async fn post_settings(State(server): State<Server>, Json(d): Json<Value>) -> Reply {
    if !d.is_object() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut changes = serde_json::Map::new();
    for (k, top) in [
        ("music_min_views", 2_000_000_000),
        ("music_min_likes", 2_000_000_000),
        ("music_max_minutes", 600),
    ] {
        if let Some(v) = d.get(k) {
            let n = v.as_f64().ok_or(StatusCode::BAD_REQUEST)? as i64;
            changes.insert(k.into(), json!(n.clamp(0, top)));
        }
    }
    if let Some(v) = d.get("music_sites") {
        let sites: Vec<_> = v
            .as_array()
            .ok_or(StatusCode::BAD_REQUEST)?
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .take(50)
            .map(str::to_lowercase)
            .collect();
        changes.insert("music_sites".into(), json!(sites));
    }
    if let Some(v) = d.get("music_proxy") {
        let proxy = text(v).trim();
        if !proxy.is_empty() && !proxy.starts_with("http://") {
            return Ok(error("Прокси — только http://хост:порт"));
        }
        changes.insert("music_proxy".into(), json!(proxy));
    }
    for k in ["normalize", "orders_first"] {
        if let Some(v) = d.get(k) {
            changes.insert(k.into(), json!(v == true));
        }
    }
    for k in ["device_self", "device_stream"] {
        if let Some(v) = d.get(k) {
            changes.insert(
                k.into(),
                json!(text(v).chars().take(200).collect::<String>()),
            );
        }
    }
    if let Some(v) = d.get("client_id") {
        let cid = v.as_str().ok_or(StatusCode::BAD_REQUEST)?;
        if let Err(err) = server.app.twitch.apply_client_id(cid).await {
            return Ok(error(format!("{err:#}")));
        }
    }
    if changes.is_empty() {
        return Ok(response(json!({})));
    }
    Ok(update_settings(&mut server.app.inner.lock(), |s| {
        s.as_object_mut().unwrap().extend(changes)
    }))
}

async fn command(State(server): State<Server>, Json(d): Json<Value>) -> Reply {
    let cmd = d["cmd"].as_str().ok_or(StatusCode::BAD_REQUEST)?;
    let app = &server.app;
    if cmd.starts_with("tw_") {
        return Ok(match app.twitch.command(&d).await {
            Ok(value) => response(value),
            Err(err) => error(err),
        });
    }
    let pid = {
        let e = app.inner.lock();
        if (cmd.starts_with("pl_") && cmd != "pl_search" || matches!(cmd, "like" | "hist_like"))
            && let Some(message) = e.lib.save_error()
            && !e.lib.can_retry()
        {
            return Ok(error(message));
        }
        match text(&d["id"]) {
            "" => e.lib.active.clone(),
            id => id.to_owned(),
        }
    };
    if matches!(cmd, "pl_search" | "pl_add") {
        return Ok(import(app, &d, &pid, cmd == "pl_search").await);
    }

    let mut e = app.inner.lock();
    let old_rev = e.lib.rev;
    let mut result = json!({});
    let name = text(&d["name"]);
    match cmd {
        "volume" if matches!(text(&d["which"]), "stream" | "self") => {
            let volume = d["value"]
                .as_f64()
                .ok_or(StatusCode::BAD_REQUEST)?
                .clamp(0., 1.);
            e.s[format!("volume_{}", text(&d["which"]))] = json!(volume);
            e.sync_volume();
            server.save_soon();
        }
        "widget_expand" => {
            e.s["widget_expand"] = json!(
                d["value"]
                    .as_i64()
                    .ok_or(StatusCode::BAD_REQUEST)?
                    .clamp(0, 60)
            );
            server.save_soon();
        }
        "widget" if store::widget_mode(&d["mode"]) => {
            return Ok(update_settings(&mut e, |s| {
                s["widget_mode"] = d["mode"].clone()
            }));
        }
        "pl_save" => e.lib.retry_save(),
        "pl_select" => {
            e.lib.select(&pid);
            e.wake();
        }
        "pl_create" => {
            e.lib.create(name, true, "");
            e.wake();
        }
        "pl_rename" => e.lib.rename(&pid, name),
        "pl_delete" => e.lib.delete(&pid),
        "pl_shuffle" => e.lib.shuffle(&pid),
        "pl_remove" => e.lib.remove(&pid, text(&d["url"])),
        "bl_add" | "bl_remove" => {
            if !e.s["blacklist"].is_array() {
                return Err(StatusCode::BAD_REQUEST);
            }
            let reply = update_settings(&mut e, |s| {
                let list = s["blacklist"].as_array_mut().unwrap();
                if cmd == "bl_add" {
                    let entry = clean(&d["entry"]);
                    if !entry.is_empty() && !list.iter().any(|v| v == &entry) {
                        list.push(json!(entry));
                    }
                } else {
                    list.retain(|v| v != &d["entry"]);
                }
            });
            if reply.0["ok"] == true {
                e.lib.rev += 1;
            }
            return Ok(reply);
        }
        _ => result = e.command(&d).ok_or(StatusCode::BAD_REQUEST)?,
    }
    if old_rev != e.lib.rev || matches!(cmd, "q_move" | "remove") {
        e.wake();
    }
    if (cmd.starts_with("pl_") || old_rev != e.lib.rev)
        && let Some(message) = e.lib.save_error()
    {
        return Ok(error(message));
    }
    Ok(response(result))
}

async fn import(app: &App, d: &Value, pid: &str, search: bool) -> Json<Value> {
    let source = if search {
        let q = clean(&d["q"]);
        if q.is_empty() {
            return error("Введите название");
        }
        format!("ytsearch5:{q}")
    } else {
        let url = text(&d["url"]).trim();
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return error("Нужна ссылка на трек или плейлист (http…)");
        }
        if app.inner.lock().lib.get(pid).is_none() {
            return error("Плейлист не найден");
        }
        url.to_owned()
    };
    let proxy = text(&app.inner.lock().s["music_proxy"]).to_owned();
    match music::listing(&source, &proxy).await {
        Ok(items) => apply_listing(app, pid, &source, proxy, search, items),
        Err(err) => error(err),
    }
}

fn apply_listing(
    app: &App,
    pid: &str,
    source: &str,
    proxy: String,
    search: bool,
    (title, mut tracks, many): (String, Vec<Value>, bool),
) -> Json<Value> {
    let found = tracks.len();
    let blacklist = store::Blacklist::new(&app.inner.lock().s);
    tracks.retain(|t| blacklist.reason(t).is_none());
    if search {
        return if tracks.is_empty() {
            error("Ничего не найдено")
        } else {
            response(json!({"results":tracks}))
        };
    }
    let mut e = app.inner.lock();
    let pid = if many {
        let Some(id) = e.lib.collection(pid, &title, source) else {
            return error("Плейлист не найден");
        };
        id
    } else {
        pid.to_owned()
    };
    // The target may have been deleted while the network request was pending.
    let Some(p) = e.lib.get(&pid) else {
        return error("Плейлист не найден");
    };
    let name = p.name.clone();
    let banned = found - tracks.len();
    let first_new = p.tracks.len();
    let added = e.lib.add(&pid, tracks);
    let bare: Vec<_> = e.lib.get(&pid).unwrap().tracks[first_new..]
        .iter()
        .filter(|t| t["duration"].as_f64().unwrap_or_default() <= 0.)
        .map(|t| text(&t["url"]).to_owned())
        .collect();
    e.wake();
    let result = response(json!({
        "added":added, "found":found, "banned":banned, "pid":pid, "name":name, "filling":bare.len()
    }));
    if !bare.is_empty() {
        tokio::spawn(fill(app.clone(), pid, bare, proxy));
    }
    if let Some(message) = e.lib.save_error() {
        return error(message);
    }
    result
}

const BACKGROUND_LIMIT: usize = 2;

async fn fill_one(app: &App, pid: &str, url: String, proxy: &str) -> Option<(String, Value)> {
    // Share two metadata slots between imports. Leave room for playback in
    // the global yt-dlp pool and recheck the playlist after waiting.
    static SLOTS: Semaphore = Semaphore::const_new(BACKGROUND_LIMIT);
    let _slot = SLOTS.acquire().await.ok()?;
    if !app
        .inner
        .lock()
        .lib
        .get(pid)?
        .tracks
        .iter()
        .any(|t| t["url"] == url && t["duration"].as_f64().unwrap_or_default() <= 0.)
    {
        return None;
    }
    let meta = music::meta(&url, proxy).await.ok()?;
    Some((url, meta))
}

async fn fill(app: App, pid: String, urls: Vec<String>, proxy: String) {
    let mut pending = stream::iter(urls)
        .map(|url| fill_one(&app, &pid, url, &proxy))
        .buffer_unordered(BACKGROUND_LIMIT);
    let mut batch = HashMap::new();
    while let Some(row) = pending.next().await {
        let Some((url, meta)) = row else { continue };
        batch.insert(url, meta);
        if batch.len() >= 10 {
            app.inner
                .lock()
                .lib
                .update_tracks(&pid, std::mem::take(&mut batch));
        }
    }
    if !batch.is_empty() {
        app.inner.lock().lib.update_tracks(&pid, batch);
    }
}

#[derive(Deserialize)]
struct Clip {
    eid: u64,
    #[serde(default)]
    t: f64,
}

async fn clip(State(server): State<Server>, Query(q): Query<Clip>) -> Result<Response, StatusCode> {
    if !q.t.is_finite() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut child = server
        .app
        .inner
        .lock()
        .clip(q.eid, q.t.max(0.))
        .ok_or(StatusCode::NOT_FOUND)?;
    let stdout = child
        .stdout
        .take()
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    // Keep ownership of the kill-on-drop ffmpeg child until OBS disconnects.
    let stream = ReaderStream::with_capacity(stdout, 65536).map(move |chunk| {
        let _keep_alive = &child;
        chunk
    });
    Ok((
        [(header::CONTENT_TYPE, "video/mp4")],
        Body::from_stream(stream),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use tower::ServiceExt;

    fn get_request(path: &str) -> Request {
        Request::get(path)
            .header(header::HOST, "127.0.0.1:8735")
            .body(Body::empty())
            .unwrap()
    }

    fn post_request(path: &str, data: Value) -> Request {
        Request::post(path)
            .header(header::HOST, "localhost:8735")
            .header(header::ORIGIN, "http://localhost:8735")
            .header(header::CONTENT_TYPE, "application/json")
            .header("X-CP-Player", "1")
            .body(Body::from(data.to_string()))
            .unwrap()
    }

    async fn json_response(router: &Router, req: Request) -> Value {
        let response = router.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    #[tokio::test]
    async fn only_local_hosts_and_panel_writes_are_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let router = router(app);
        let pause = || post_request("/api/cmd", json!({"cmd":"pause"}));
        let mut no_header = pause();
        no_header.headers_mut().remove("X-CP-Player");
        let mut remote = pause();
        remote
            .headers_mut()
            .insert(header::ORIGIN, "https://example.com".parse().unwrap());
        let mut rebinding = get_request("/api/state");
        rebinding
            .headers_mut()
            .insert(header::HOST, "evil.test:8735".parse().unwrap());
        for req in [no_header, remote, rebinding] {
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status(),
                StatusCode::FORBIDDEN
            );
        }
        let mut local = pause();
        local.headers_mut().remove(header::ORIGIN);
        assert_eq!(json_response(&router, local).await["ok"], true);
    }

    #[tokio::test]
    async fn obs_pages_are_byte_identical_and_widget_receives_state() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let router = router(app);
        for (path, html) in [
            ("/panel", &include_bytes!("../web/panel.html")[..]),
            ("/widget", &include_bytes!("../web/widget.html")[..]),
        ] {
            let res = router.clone().oneshot(get_request(path)).await.unwrap();
            assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
            assert_eq!(to_bytes(res.into_body(), 1024 * 1024).await.unwrap(), html);
        }
        for cmd in [
            json!({"cmd":"widget","mode":"clip"}),
            json!({"cmd":"widget_expand","value":70}),
            json!({"cmd":"volume","which":"self","value":0.3}),
            json!({"cmd":"seek","t":1}),
            json!({"cmd":"play_now","eid":999}),
        ] {
            assert_eq!(
                json_response(&router, post_request("/api/cmd", cmd)).await["ok"],
                true
            );
        }
        let s = json_response(&router, get_request("/api/state")).await;
        assert_eq!(s["widget"], "clip");
        assert_eq!(s["expand"], 60);
        assert_eq!(s["volume_self"], 0.3);
        assert_eq!(s["twitch"]["client_id"], false);
        assert_eq!(
            json_response(&router, get_request("/api/levels")).await,
            json!([])
        );
        assert_eq!(
            router
                .oneshot(get_request("/clip?eid=9&t=10.4"))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn playlist_write_errors_are_visible_and_retry_does_not_repeat_the_action() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let router = router(app.clone());
        let path = dir.path().join("playlists.json");
        let backup = dir.path().join("original.json");
        std::fs::rename(&path, &backup).unwrap();
        std::fs::create_dir(&path).unwrap();

        let command = |cmd| post_request("/api/cmd", cmd);
        let create = command(json!({"cmd":"pl_create","name":"Тест"}));
        let reply = json_response(&router, create).await;
        assert_eq!(reply["ok"], false);
        assert!(text(&reply["error"]).contains("playlists.json"));
        let state = json_response(&router, get_request("/api/state")).await;
        assert_eq!(state["library_error"], reply["error"]);
        assert_eq!(state["library_retry"], true);
        let save = || command(json!({"cmd":"pl_save"}));
        assert_eq!(json_response(&router, save()).await["ok"], false);

        let pid = app.inner.lock().lib.active.clone();
        let url = "https://example.test/music?track=101";
        let tracks = vec![json!({"url":url,"title":"Черновик","duration":180})];
        let result = apply_listing(
            &app,
            &pid,
            url,
            String::new(),
            false,
            ("".into(), tracks, false),
        );
        assert_eq!(result.0["ok"], false);
        assert!(text(&result.0["error"]).contains("playlists.json"));

        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&backup, &path).unwrap();
        assert_eq!(store::Library::load(dir.path()).lists.len(), 1);
        assert_eq!(json_response(&router, save()).await["ok"], true);
        let state = json_response(&router, get_request("/api/state")).await;
        assert!(state["library_error"].is_null());
        assert_eq!(state["library_retry"], false);
        let saved = store::Library::load(dir.path());
        assert_eq!(saved.lists.len(), 2);
        assert_eq!(saved.get(&pid).unwrap().tracks.len(), 1);

        // A later failure in the background metadata updater must also be visible.
        std::fs::rename(&path, &backup).unwrap();
        std::fs::create_dir(&path).unwrap();
        app.inner
            .lock()
            .lib
            .update_tracks(&pid, HashMap::from([(url.into(), json!({"title":"Трек"}))]));
        let state = json_response(&router, get_request("/api/state")).await;
        assert_eq!(state["library_retry"], true);
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(json_response(&router, save()).await["ok"], true);
        assert_eq!(
            store::Library::load(dir.path()).get(&pid).unwrap().tracks[0]["title"],
            "Трек"
        );
    }

    #[tokio::test]
    async fn stale_or_duplicate_tracks_do_not_start_background_lookups() {
        use futures_util::FutureExt;
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let url = "http://127.0.0.1:9/music?track=101";
        let track = json!({"url":url,"title":"Test","duration":0});
        let pid = {
            let mut e = app.inner.lock();
            let id = e.lib.create("Список", true, "");
            e.lib.add(&id, vec![track.clone()]);
            id
        };
        let result = apply_listing(
            &app,
            &pid,
            url,
            String::new(),
            false,
            ("".into(), vec![track], false),
        );
        assert_eq!(result.0["filling"], 0);
        assert_eq!(result.0["added"], 0);
        // Stale jobs return immediately, without awaiting an external process.
        app.inner.lock().lib.remove(&pid, url);
        let lookup = || fill_one(&app, &pid, url.into(), "").now_or_never();
        assert_eq!(lookup(), Some(None));
        app.inner.lock().lib.delete(&pid);
        assert_eq!(lookup(), Some(None));
    }

    #[tokio::test]
    async fn unreadable_original_cannot_be_overwritten_by_the_fallback_library() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("playlists.json");
        std::fs::create_dir(&path).unwrap();
        let (app, _) = App::new(dir.path());
        let router = router(app);
        let state = json_response(&router, get_request("/api/state")).await;
        assert!(state["library_error"].is_string());
        assert_eq!(state["library_retry"], false);
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, b"original").unwrap();
        for cmd in ["pl_create", "pl_save"] {
            let req = post_request("/api/cmd", json!({"cmd":cmd}));
            assert_eq!(json_response(&router, req).await["ok"], false);
        }
        assert_eq!(std::fs::read(path).unwrap(), b"original");
    }

    #[tokio::test]
    async fn failed_settings_writes_return_errors_and_keep_previous_values() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let router = router(app.clone());
        let before = app.inner.lock().s.clone();
        let path = dir.path().join("player.json");
        std::fs::rename(&path, dir.path().join("original.json")).unwrap();
        std::fs::create_dir(path).unwrap();
        for req in [
            post_request("/api/settings", json!({"orders_first":true})),
            post_request("/api/cmd", json!({"cmd":"widget","mode":"off"})),
            post_request("/api/cmd", json!({"cmd":"bl_add","entry":"запрет"})),
        ] {
            let reply = json_response(&router, req).await;
            assert_eq!(reply["ok"], false);
            assert!(text(&reply["error"]).contains("player.json"));
            assert_eq!(app.inner.lock().s, before);
        }
    }

    #[tokio::test]
    async fn settings_validation_and_library_commands_are_persistent() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let router = router(app);
        let invalid = post_request(
            "/api/settings",
            json!({"music_proxy":"socks://test","orders_first":true}),
        );
        assert_eq!(json_response(&router, invalid).await["ok"], false);
        assert_eq!(store::settings(dir.path())["orders_first"], false);
        let valid = post_request(
            "/api/settings",
            json!({"music_sites":[" Example.COM ",""],"music_max_minutes":777,"orders_first":true}),
        );
        assert_eq!(json_response(&router, valid).await["ok"], true);
        for cmd in [
            json!({"cmd":"pl_create","name":"Музыка"}),
            json!({"cmd":"bl_add","entry":"  стоп   слово "}),
        ] {
            assert_eq!(
                json_response(&router, post_request("/api/cmd", cmd)).await["ok"],
                true
            );
        }
        let s = store::settings(dir.path());
        assert_eq!(s["orders_first"], true);
        assert_eq!(s["music_sites"], json!(["example.com"]));
        assert_eq!(s["music_max_minutes"], 600);
        let l = json_response(&router, get_request("/api/library")).await;
        assert_eq!(l["lists"][1]["name"], "Музыка");
        assert_eq!(l["blacklist"], json!(["стоп слово"]));
        assert_eq!(store::Library::load(dir.path()).active, l["active"]);
    }
}
