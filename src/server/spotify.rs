//! Import Spotify catalog metadata. Only matched YouTube recordings go to the
//! regular playlist and manual queue code. No access tokens reach the dock.
mod api;
mod matching;
mod mix;
mod public;
#[cfg(test)]
mod tests;

use super::{Server, apply_listing, clean, error, response, restarted, text};
use crate::{i18n, music};
use api::{Api, Playlist};
use axum::Json;
use futures_util::{StreamExt, stream};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, OnceLock},
};
use tokio::task::AbortHandle;

#[derive(Default, Clone)]
pub(super) struct State {
    api: Arc<OnceLock<Api>>,
    jobs: Arc<Mutex<VecDeque<Job>>>,
}

fn valid_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

// Never request a panel-supplied URL. Rebuild the public link without tracking
// or private sharing parameters, and call only the fixed catalog API hosts.
fn source(input: &str) -> Option<(String, String)> {
    let parse = |kind: &str, id: &str| {
        (matches!(kind, "track" | "playlist" | "album") && valid_id(id))
            .then(|| (kind.to_owned(), id.to_owned()))
    };
    let input = input.trim();
    if let Some(uri) = input.strip_prefix("spotify:") {
        let (kind, id) = uri.split_once(':')?;
        return parse(kind, id);
    }
    let url = url::Url::parse(input).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("open.spotify.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let path: Vec<_> = url.path().trim_matches('/').split('/').collect();
    match path.as_slice() {
        [kind, id] => parse(kind, id),
        [locale, kind, id] if locale.starts_with("intl-") || *locale == "embed" => parse(kind, id),
        ["user", _, "playlist", id] => parse("playlist", id),
        _ => None,
    }
}

// A shortened share link needs only its redirect header. Never authorize
// the shortener, fetch a redirect destination or forward query parameters.
fn short_link(input: &str) -> Option<String> {
    let url = url::Url::parse(input.trim()).ok()?;
    let host = url.host_str()?;
    let code = url.path().strip_prefix('/')?;
    (url.scheme() == "https"
        && matches!(host, "spotify.link" | "spoti.fi")
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && (3..=128).contains(&code.len())
        && code
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')))
    .then(|| format!("https://{host}/{code}"))
}

async fn expand(link: String) -> Option<(String, String)> {
    let response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .ok()?
        .get(link)
        .send()
        .await
        .ok()?;
    if !response.status().is_redirection() {
        return None;
    }
    source(
        response
            .headers()
            .get(reqwest::header::LOCATION)?
            .to_str()
            .ok()?,
    )
}

fn expired() -> Json<Value> {
    error(i18n::text(
        "Цель импорта или настройки источников изменились. Повторите импорт",
        "The import destination or source settings changed. Import again.",
    ))
}

fn enable_youtube() -> Json<Value> {
    error(i18n::text(
        "Включите YouTube в источниках музыки для подбора записей из Spotify",
        "Enable YouTube in Music sources to match Spotify tracks.",
    ))
}

pub(super) async fn command(server: &Server, d: &Value) -> Json<Value> {
    if d["instance"] != server.app.inner.lock().instance {
        return error(restarted());
    }
    let state = &server.spotify;
    let cmd = text(&d["cmd"]);
    match cmd {
        "spotify_dashboard" => {
            crate::open_url("https://developer.spotify.com/dashboard");
            return response(json!({}));
        }
        "spotify_open_search" => {
            let query = clean(&d["q"]);
            if query.is_empty() || query.chars().count() > 250 {
                return error(i18n::text("Проверьте запрос", "Check your query."));
            }
            let mut url = url::Url::parse("https://open.spotify.com/search").unwrap();
            url.path_segments_mut().unwrap().push(&query);
            crate::open_url(url.as_str());
            return response(json!({}));
        }
        "spotify_open" => {
            let id = text(&d["id"]);
            if !valid_id(id) {
                return error(i18n::text("Неверный ID трека", "Invalid track ID."));
            }
            crate::open_url(&format!("https://open.spotify.com/track/{id}"));
            return response(json!({}));
        }
        "spotify_progress" | "spotify_cancel" => return state.progress(d),
        _ => {}
    }
    let api = state.api.get_or_init(|| {
        let dir = server.app.inner.lock().dir.clone();
        Api::new(&dir)
    });
    match cmd {
        "spotify_status" => {
            let mut status = api.status();
            status["ok"] = json!(true);
            Json(status)
        }
        "spotify_login" => match api.login(text(&d["client_id"]).trim()).await {
            Ok(url) => {
                crate::open_url(&url);
                response(json!({}))
            }
            Err(reason) => error(reason),
        },
        "spotify_logout" => {
            state.cancel_active();
            match api.logout() {
                Ok(()) => response(json!({})),
                Err(reason) => error(reason),
            }
        }
        "spotify_search" | "spotify_import" => {
            let route = server.import_settings();
            if music::allow("https://youtube.com", &route).is_err() {
                return enable_youtube();
            }
            if cmd == "spotify_import" {
                if let Some(data) = d.get("mix") {
                    let mix = match mix::parse(data) {
                        Ok(mix) => mix,
                        Err(reason) => return error(reason),
                    };
                    let target = Some(("playlist".to_owned(), mix.id.clone()));
                    return start(server, api, d, route, target, Some(mix));
                }
                let input = text(&d["url"]);
                let target = if let Some(link) = short_link(input) {
                    expand(link).await
                } else {
                    source(input)
                };
                return start(server, api, d, route, target, None);
            }
            let query = clean(&d["q"]);
            if query.is_empty() {
                return error(i18n::text("Введите название", "Enter a title."));
            }
            if api.status()["connected"] != true {
                return login_required();
            }
            match api.search(&query).await {
                Ok(_) if server.import_settings() != route => expired(),
                Ok(songs) => {
                    let results: Vec<_> = songs
                        .into_iter()
                        .map(|song| {
                            let mut row = json!(song);
                            row["url"] =
                                json!(format!("https://open.spotify.com/track/{}", song.id));
                            row
                        })
                        .collect();
                    response(json!({"results":results}))
                }
                Err(failure) => response(json!({
                    "error": failure.reason, "open_search": failure.restricted,
                })),
            }
        }
        _ => error(i18n::text(
            "Неизвестная команда Spotify",
            "Unknown Spotify command.",
        )),
    }
}

fn login_required() -> Json<Value> {
    response(json!({"login_required":true,"error":i18n::text(
        "Для поиска в Luma подключите Spotify или вставьте открытую ссылку",
        "Connect Spotify to search in Luma, or paste a public link.",
    )}))
}

struct Job {
    key: String,
    pid: Option<String>,
    total: usize,
    processed: usize,
    matched: usize,
    result: Option<Value>,
    task: AbortHandle,
}

impl Job {
    fn cancel(&mut self) {
        self.task.abort();
        self.result = Some(error(i18n::text("Импорт отменён", "Import cancelled.")).0);
    }

    fn view(&self) -> Json<Value> {
        response(json!({
            "job": self.key, "id":self.pid.as_deref().unwrap_or_default(), "queue":self.pid.is_none(),
            "total":self.total, "processed":self.processed, "matched":self.matched,
            "skipped":self.processed - self.matched, "done":self.result.is_some(), "result":self.result
        }))
    }
}

impl State {
    fn cancel_active(&self) {
        if let Some(job) = self.jobs.lock().front_mut().filter(|j| j.result.is_none()) {
            job.cancel();
        }
    }

    fn progress(&self, d: &Value) -> Json<Value> {
        let mut jobs = self.jobs.lock();
        let key = text(&d["job"]);
        if key.is_empty() && d["cmd"] == "spotify_progress" {
            return jobs
                .front()
                .filter(|j| j.result.is_none())
                .map_or_else(|| response(json!({"job":""})), Job::view);
        }
        let Some(job) = jobs.iter_mut().find(|j| j.key == key) else {
            return error(i18n::text(
                "Задача импорта не найдена",
                "Import job not found.",
            ));
        };
        if d["cmd"] == "spotify_cancel" && job.result.is_none() {
            job.cancel();
        }
        job.view()
    }

    // Cancellation and the final library write must be mutually exclusive.
    fn update(&self, key: &str, action: impl FnOnce(&mut Job)) {
        if let Some(job) = self
            .jobs
            .lock()
            .front_mut()
            .filter(|j| j.key == key && j.result.is_none())
        {
            action(job);
        }
    }
}

fn start(
    server: &Server,
    api: &Api,
    d: &Value,
    route: Value,
    target: Option<(String, String)>,
    mix: Option<mix::Import>,
) -> Json<Value> {
    let Some((kind, id)) = target else {
        return error(i18n::text(
            "Нужна полная ссылка open.spotify.com на трек, альбом или плейлист",
            "Enter a full open.spotify.com track, album or playlist link.",
        ));
    };
    let pid = if d["queue"] == true {
        if kind != "track" {
            return error(i18n::text(
                "В очередь можно добавить один трек",
                "Queue a single track.",
            ));
        }
        None
    } else {
        let e = server.app.inner.lock();
        let pid = text(&d["id"]);
        if e.lib.get(pid).is_none() {
            return expired();
        }
        if let Some(message) = e.lib.save_error()
            && !e.lib.can_retry()
        {
            return error(message);
        }
        Some(pid.to_owned())
    };
    let mut jobs = server.spotify.jobs.lock();
    if jobs.front().is_some_and(|j| j.result.is_none()) {
        return error(i18n::text(
            "Импорт Spotify уже идёт",
            "A Spotify import is in progress.",
        ));
    }
    let key = rand::random::<u64>().to_string();
    let task = tokio::spawn(run(
        server.clone(),
        key.clone(),
        api.clone(),
        kind,
        id,
        route,
        mix,
    ));
    jobs.truncate(3);
    jobs.push_front(Job {
        key: key.clone(),
        pid,
        total: 0,
        processed: 0,
        matched: 0,
        result: None,
        task: task.abort_handle(),
    });
    response(json!({"job":key}))
}

// A connected account can have less catalog access than the public card.
// Use one source for the entire import, even if a later page was denied.
async fn metadata(
    api: &Api,
    kind: &str,
    id: &str,
    card: impl Future<Output = Result<Playlist, String>>,
) -> Result<(Playlist, bool), String> {
    if api.status()["connected"] != true {
        return card.await.map(|list| (list, true));
    }
    let result = match kind {
        "playlist" => api.playlist(id).await,
        "album" => api.album(id).await,
        _ => api.track(id).await.map(|song| Playlist {
            title: String::new(),
            songs: vec![song],
            skipped: 0,
        }),
    };
    match result {
        Ok(list) => Ok((list, false)),
        Err(failure) if failure.restricted => card
            .await
            .map(|list| (list, true))
            .map_err(|_| failure.reason),
        Err(failure) => Err(failure.reason),
    }
}

async fn run(
    server: Server,
    key: String,
    api: Api,
    kind: String,
    id: String,
    route: Value,
    mix: Option<mix::Import>,
) {
    let state = &server.spotify;
    let (result, mut rows) = if let Some(mix) = mix {
        (Ok((mix.list, false)), mix.rows)
    } else {
        (
            metadata(&api, &kind, &id, public::read(&kind, &id)).await,
            Default::default(),
        )
    };
    let imported = !rows.is_empty();
    let (mut list, public) = match result {
        Ok(list) => list,
        Err(reason) => {
            state.update(&key, |job| job.result = Some(error(reason).0));
            return;
        }
    };
    if server.import_settings() != route {
        state.update(&key, |job| job.result = Some(expired().0));
        return;
    }
    // The local library stores each recording once. Skip repeated Spotify
    // IDs before launching extractors, keeping the first occurrence in place.
    let count = list.songs.len() + list.skipped;
    let total = if imported {
        count
    } else {
        count.min(api::MAX_ITEMS)
    };
    let mut seen = HashSet::new();
    list.songs.retain(|song| seen.insert(song.id.clone()));
    state.update(&key, |job| {
        job.total = total;
        job.processed = total - list.songs.len();
    });
    let mut remaining = list.songs.len();
    let items = stream::iter(list.songs)
        .map(|song| {
            let attrs = rows.remove(&song.id);
            let lookup = matching::lookup(song, &route);
            async move {
                let mut hit = lookup.await?;
                if let (Some(row), Some(attrs)) = (&mut hit, attrs) {
                    row["spotify_mix"] = attrs;
                }
                Ok::<_, String>(hit)
            }
        })
        .buffered(super::BACKGROUND_LIMIT);
    futures_util::pin_mut!(items);
    let mut hits = Vec::new();
    let mut failures = 0;
    while let Some(outcome) = items.next().await {
        remaining -= 1;
        if server.import_settings() != route {
            state.update(&key, |job| job.result = Some(expired().0));
            return;
        }
        match outcome {
            Ok(hit) => {
                failures = 0;
                hits.extend(hit);
            }
            Err(reason) => {
                failures += 1;
                if failures >= 4 || (hits.is_empty() && remaining == 0) {
                    state.update(&key, |job| job.result = Some(error(reason).0));
                    return;
                }
            }
        }
        state.update(&key, |job| {
            job.processed += 1;
            job.matched = hits.len();
        });
    }
    let link = format!("https://open.spotify.com/{kind}/{id}");
    state.update(&key, |job| {
        let mut result = commit(
            &server,
            job.pid.as_deref(),
            &link,
            &route,
            &list.title,
            hits,
            kind != "track",
        )
        .0;
        if imported && result["ok"] == true && result["added"].as_u64().unwrap_or_default() > 0 {
            let count = server
                .app
                .inner
                .lock()
                .enable_reference_mix(text(&result["pid"]));
            result["mix_pairs"] = count.into();
        }
        if count > total {
            result["truncated"] = true.into();
        }
        if public && kind != "track" {
            result["public_card"] = true.into();
        }
        job.result = Some(result);
    });
}

fn commit(
    server: &Server,
    pid: Option<&str>,
    link: &str,
    route: &Value,
    title: &str,
    mut hits: Vec<Value>,
    collection: bool,
) -> Json<Value> {
    if hits.is_empty() {
        return error(i18n::text(
            "Подходящих записей на YouTube не найдено",
            "No matching YouTube recordings found.",
        ));
    }
    let mut e = server.app.inner.lock();
    if Server::route(&e) != *route
        || hits
            .iter()
            .any(|t| music::allow(text(&t["url"]), route).is_err())
    {
        return expired();
    }
    let Some(pid) = pid else {
        return response(e.enqueue_manual(hits.pop().unwrap()));
    };
    if let Some(message) = e.lib.save_error()
        && !e.lib.can_retry()
    {
        return error(message);
    }
    drop(e);
    apply_listing(
        &server.app,
        pid,
        link,
        route.clone(),
        (title.to_owned(), hits, collection, false),
    )
}
