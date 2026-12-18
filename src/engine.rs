//! Queue ownership, player controls and order accounting.
//! All state transitions hold the same short lock. No lock spans a network or audio wait.
use crate::{
    Shared,
    audio::Playback,
    media::{Cache, Source, clip},
    music::{self, Track, string},
    store::{self, Library, url_key},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{Notify, OnceCell, mpsc::UnboundedSender},
    time::sleep,
};

const REFUND_BEFORE: f64 = 30.;
const RETRIES: u8 = 2;
const LOOKAHEAD: usize = 2;
type Ready = Arc<OnceCell<Result<Arc<Track>, music::Unavailable>>>;

struct Preload {
    item: Entry,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum Lookup {
    Preload,
    Start,
    Alternate,
    Recover,
}

#[derive(Clone)]
enum Origin {
    Playlist(String),
    Order(String),
    Replay,
}

#[derive(Clone)]
struct Entry {
    id: u64,
    origin: Origin,
    meta: Value,
    user: String,
    ready: Ready,
    // Keep the playlist URL stable when an alternate recording plays.
    alternative: Option<String>,
    // Audio actually rendered across pauses, seeks and requeues. A seek is not listening time.
    heard: f64,
}

impl Entry {
    fn url(&self) -> &str {
        string(&self.meta, "url")
    }
    fn key(&self) -> String {
        url_key(self.url())
    }
    fn duration(&self) -> f64 {
        self.meta["duration"].as_f64().unwrap_or_default()
    }
    fn kind(&self) -> &str {
        match self.origin {
            Origin::Order(_) => "order",
            Origin::Playlist(_) => "playlist",
            Origin::Replay => "replay",
        }
    }
    fn view(&self) -> Value {
        json!({"eid":self.id,"title":string(&self.meta,"title"),"artist":string(&self.meta,"artist"),
          "duration":self.duration(),"thumbnail":string(&self.meta,"thumbnail"),"user":self.user})
    }
    fn audio_key(&self) -> String {
        if let Some(page) = &self.alternative {
            return url_key(page);
        }
        if let Some(t) = self.track()
            && t.site == "soundcloud.com"
            && music::fallback::youtube(self.url())
        {
            return url_key(string(&t.meta, "url"));
        }
        self.key()
    }

    async fn resolve(&self, settings: &Value, mode: Lookup) -> Result<Arc<Track>> {
        // Share both successful lookups and definite rights blocks with
        // playback. Network errors leave the cell empty for recovery.
        self.ready
            .get_or_try_init(|| async {
                let page = self.alternative.as_deref().unwrap_or(self.url());
                let can_switch = mode != Lookup::Recover
                    && self.heard == 0.
                    && music::fallback::youtube(page)
                    && music::fallback::enabled(settings);
                let proxy = string(settings, "music_proxy");
                let result = if mode == Lookup::Alternate && can_switch {
                    // The decoder received no audio from either YouTube URL.
                    Err(anyhow::anyhow!("YouTube не отдал звук"))
                } else {
                    let lookup = music::resolve(page, proxy).await;
                    if can_switch
                        && lookup
                            .as_ref()
                            .is_err_and(|e| !e.is::<music::Unavailable>())
                    {
                        // Retry transient extraction failures during prefetch,
                        // so the fallback can be ready before the switch.
                        music::resolve(page, proxy).await
                    } else {
                        lookup
                    }
                };
                match result {
                    Ok(track) => Ok(Ok(Arc::new(track))),
                    Err(err) if can_switch => {
                        let other = music::fallback::find(
                            &self.meta,
                            settings,
                            matches!(self.origin, Origin::Order(_)),
                        )
                        .await;
                        match other {
                            Ok(track) => Ok(Ok(Arc::new(track))),
                            // A temporary outage during prefetch can be over by
                            // the time the listener actually reaches this song.
                            Err(_)
                                if mode == Lookup::Preload && !err.is::<music::Unavailable>() =>
                            {
                                Err(err)
                            }
                            Err(why) => Ok(Err(music::Unavailable(format!("{err}. {why}")))),
                        }
                    }
                    Err(err) => err.downcast::<music::Unavailable>().map(Err),
                }
            })
            .await?
            .clone()
            .map_err(Into::into)
    }
    fn track(&self) -> Option<&Arc<Track>> {
        self.ready.get()?.as_ref().ok()
    }
    fn fill(&mut self, t: &Track) {
        for k in ["title", "artist", "thumbnail"] {
            if !string(&t.meta, k).is_empty() {
                self.meta[k] = t.meta[k].clone();
            }
        }
        if t.meta["duration"].as_f64().is_some_and(|d| d > 0.) {
            self.meta["duration"] = t.meta["duration"].clone();
        }
    }
}

pub struct Engine {
    instance: u32,
    // The panel and widget poll several times per second. Parse the playlist
    // URLs once per track or library change rather than on every poll.
    like_cache: Cell<Option<(u64, u64, bool)>>,
    pub s: Value,
    pub lib: Library,
    pub dir: PathBuf,
    cache: Arc<Cache>,
    reply: UnboundedSender<(String, bool)>,
    current: Option<Entry>,
    orders: VecDeque<Entry>,
    previous: VecDeque<Entry>,
    resume: Option<(Entry, f64)>,
    upcoming: Vec<Preload>,
    position: f64,
    playback: Playback,
    paused: bool,
    fails: u8,
    generation: u64,
    session: u64,
    changed: Arc<Notify>,
    notices: VecDeque<Value>,
    added: Value,
    log: VecDeque<Value>,
    log_rev: u64,
    next_id: u64,
}

impl Engine {
    pub fn new(dir: &Path, reply: UnboundedSender<(String, bool)>) -> Self {
        let history = store::read_json(&dir.join("history.json"), json!([]));
        let mut log: VecDeque<_> = history
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v.is_object())
            .cloned()
            .collect();
        Self::trim_history(&mut log);
        let next_id = log
            .iter()
            .filter_map(|v| v["id"].as_u64())
            .max()
            .unwrap_or_default()
            + 1;
        Self {
            instance: rand::random(),
            like_cache: Cell::new(None),
            s: store::settings(dir),
            lib: Library::load(dir),
            dir: dir.into(),
            cache: Cache::new(dir),
            reply,
            current: None,
            orders: VecDeque::new(),
            previous: VecDeque::new(),
            resume: None,
            upcoming: Vec::new(),
            position: 0.,
            playback: Playback::new(),
            paused: false,
            fails: 0,
            generation: 0,
            session: 0,
            changed: Arc::new(Notify::new()),
            notices: VecDeque::new(),
            added: Value::Null,
            log,
            log_rev: 1,
            next_id,
        }
    }

    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
    fn entry(&mut self, origin: Origin, meta: Value, user: String) -> Entry {
        Entry {
            id: self.id(),
            origin,
            meta,
            user,
            ready: Ready::default(),
            alternative: None,
            heard: 0.,
        }
    }
    pub fn notice(&mut self, text: impl Into<String>) {
        let id = self.id();
        let text = text.into();
        crate::log(&text);
        if self.notices.len() >= 20 {
            self.notices.pop_front();
        }
        self.notices.push_back(json!({"id":id,"text":text}));
    }

    pub fn try_save_settings(&mut self) -> Result<()> {
        store::write_json(&self.dir.join("player.json"), &self.s)
            .context("Не удалось сохранить настройки в player.json")
    }

    pub fn save_settings(&mut self) {
        if let Err(e) = self.try_save_settings() {
            self.notice(format!("{e:#}"));
        }
    }

    pub fn sync_volume(&self) {
        self.playback.volume(
            self.s["volume_self"].as_f64().unwrap_or(0.5),
            self.s["volume_stream"].as_f64().unwrap_or(0.7),
        );
    }

    pub fn wake(&self) {
        self.changed.notify_one();
    }
    fn elapsed(&self) -> f64 {
        self.position + self.playback.played()
    }

    // A previous decoder finishing after a seek or replacement must never
    // finish the new entry, even when both entries refer to the same URL.
    fn interrupt(&mut self, pos: f64) {
        if let Some(item) = &mut self.current {
            item.heard += self.playback.heard();
        }
        self.generation += 1;
        self.playback = Playback::new();
        self.sync_volume();
        self.position = pos;
        self.wake();
    }

    // Keep outstanding decisions across restarts even during a long Twitch outage.
    fn trim_history(log: &mut VecDeque<Value>) {
        let older = log.len().saturating_sub(200);
        if older > 0 {
            let mut index = 0;
            log.retain(|row| {
                index += 1;
                index > older || row["status"] == "pending"
            });
        }
    }

    fn save_history(&mut self) {
        Self::trim_history(&mut self.log);
        self.log_rev += 1;
        if let Err(e) = store::write_json(&self.dir.join("history.json"), &self.log) {
            self.notice(format!("История заказов: {e}"));
        }
    }

    fn record(&mut self, decision: &str, item: &Entry, reason: &str) {
        let Origin::Order(oid) = &item.origin else {
            return;
        };
        let id = self.id();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.log.push_back(json!({"id":id,"time":now,"status":"pending","decision":decision,
            "oid":oid,"reason":reason,
            "user":item.user,"title":string(&item.meta,"title"),"artist":string(&item.meta,"artist"),
            "thumbnail":string(&item.meta,"thumbnail"),"url":item.url(),"duration":item.duration()}));
    }

    pub fn pending_answers(&self) -> Vec<(String, bool)> {
        self.log
            .iter()
            .filter(|v| v["status"] == "pending")
            .filter_map(|v| Some((v["oid"].as_str()?.to_owned(), v["decision"] == "played")))
            .collect()
    }

    pub fn confirm_order(&mut self, oid: &str, accepted: bool) {
        let Some(row) = self
            .log
            .iter_mut()
            .find(|row| row["status"] == "pending" && row["oid"] == oid)
        else {
            return;
        };
        let expected = row["decision"] == "played";
        let status = if accepted {
            "played"
        } else if row["decision"] == "refused" {
            "refused"
        } else {
            "refund"
        };
        row["status"] = json!(status);
        if let Some(map) = row.as_object_mut() {
            map.remove("decision");
            map.remove("oid");
        }
        if accepted != expected {
            row["reason"] = json!(if accepted {
                "Twitch отметил заказ выполненным"
            } else {
                "Twitch отменил заказ"
            });
            self.notice("Статус заказа в Twitch отличался от ожидаемого. История обновлена");
        }
        self.save_history();
    }

    pub fn cancel_orders(&mut self) {
        let before = self.log.len();
        // Twitch::stop sends the cancellations. Never enqueue those decisions twice.
        if matches!(
            self.current.as_ref().map(|e| &e.origin),
            Some(Origin::Order(_))
        ) {
            let item = self.current.take().unwrap();
            self.interrupt(0.);
            self.record("refund", &item, "Выход из Twitch");
        }
        while let Some(item) = self.orders.pop_front() {
            self.record("refund", &item, "Выход из Twitch");
        }
        if self.log.len() != before {
            self.save_history();
        }
        self.added = Value::Null;
        self.wake();
    }
    fn answer(&mut self, e: &Entry, accepted: bool, reason: &str) {
        if let Origin::Order(oid) = &e.origin {
            self.record(if accepted { "played" } else { "refund" }, e, reason);
            self.save_history();
            let _ = self.reply.send((oid.clone(), accepted));
            if !accepted {
                self.notice(format!(
                    "Заказ от {} не сыгран: {reason}. Запрошен возврат баллов",
                    e.user
                ));
            }
        }
    }

    pub fn history(&self) -> Value {
        let liked: HashSet<_> = self
            .lib
            .like_target()
            .into_iter()
            .flat_map(|p| &p.tracks)
            .map(|t| url_key(string(t, "url")))
            .collect();
        let items: Vec<_> = self
            .log
            .iter()
            .rev()
            .take(200)
            .cloned()
            .map(|mut v| {
                if let Some(fields) = v.as_object_mut() {
                    fields.remove("oid");
                    fields.remove("decision");
                }
                let url = string(&v, "url");
                v["liked"] = json!(!url.is_empty() && liked.contains(&url_key(url)));
                v
            })
            .collect();
        json!({"rev":self.log_rev,"items":items})
    }

    fn playlist_entry(&mut self, pid: &str, index: usize) -> Option<Entry> {
        let meta = self.lib.get(pid)?.tracks.get(index)?.clone();
        let key = url_key(string(&meta, "url"));
        if let Some(job) = self.upcoming.iter().find(|job| {
            job.item.key() == key
                && matches!(&job.item.origin,Origin::Playlist(id) if id==pid)
                && self.current.as_ref().is_none_or(|e| e.id != job.item.id)
        }) {
            return Some(Entry {
                meta,
                ..job.item.clone()
            });
        }
        Some(self.entry(Origin::Playlist(pid.into()), meta, String::new()))
    }

    fn select_entry(&mut self, e: Entry, pos: f64) {
        if let Origin::Playlist(id) = &e.origin
            && let Some(i) = self.lib.find(id, e.url())
        {
            self.lib.set_pos(id, i + 1);
        }
        self.interrupt(pos);
        self.current = Some(e);
    }

    fn take_next(&mut self) {
        if let Some(o) = self.orders.pop_front() {
            self.select_entry(o, 0.);
        } else if let Some((pl, i)) = self.lib.peek() {
            let pid = pl.id.clone();
            let url = string(&pl.tracks[i], "url");
            if let Some((e, at)) = self.resume.take()
                && e.url() == url
                && matches!(&e.origin,Origin::Playlist(id) if id==&pid)
            {
                self.select_entry(e, at);
            } else if let Some(e) = self.playlist_entry(&pid, i) {
                self.select_entry(e, 0.);
            }
        }
    }

    // Predict take_next without advancing a playlist or consuming an order.
    fn lookahead(&mut self) -> Vec<Entry> {
        let mut next: Vec<_> = self.orders.iter().take(LOOKAHEAD).cloned().collect();
        let Some((p, i)) = self.lib.peek() else {
            return next;
        };
        let (pid, len) = (p.id.clone(), p.tracks.len());
        for offset in 0..len.min(LOOKAHEAD - next.len()) {
            let index = (i + offset) % len;
            if offset == 0
                && let Some((e, _)) = &self.resume
                && matches!(&e.origin, Origin::Playlist(id) if id == &pid)
                && e.url() == string(&self.lib.get(&pid).unwrap().tracks[index], "url")
            {
                next.push(e.clone());
            } else if let Some(item) = self.playlist_entry(&pid, index) {
                next.push(item);
            }
        }
        next
    }

    fn prefetch_next(&mut self) {
        let mut wanted = HashSet::new();
        if let Some(current) = &self.current {
            wanted.insert(current.audio_key());
            wanted.insert(current.key());
        }
        let mut next = self.lookahead();
        next.retain(|e| {
            let fresh = wanted.insert(e.key());
            wanted.insert(e.audio_key());
            fresh
        });
        self.cache.retain_jobs(&wanted);
        let mut old = std::mem::take(&mut self.upcoming);
        for item in next {
            if let Some(i) = old.iter().position(|job| job.item.id == item.id) {
                self.upcoming.push(old.swap_remove(i));
                continue;
            }
            let cache = self.cache.clone();
            let settings = self.s.clone();
            let pending = item.clone();
            let task = tokio::spawn(async move {
                if cache.file(&pending.audio_key()).is_none()
                    && let Ok(t) = pending.resolve(&settings, Lookup::Preload).await
                {
                    let duration = t.meta["duration"]
                        .as_f64()
                        .filter(|d| *d > 0.)
                        .unwrap_or(pending.duration());
                    cache.fetch(
                        pending.audio_key(),
                        t,
                        duration,
                        settings["normalize"] == true,
                    );
                }
            });
            self.upcoming.push(Preload { item, task });
        }
        for job in old {
            // A promoted item shares its in-flight lookup with play_current.
            if self.current.as_ref().is_some_and(|e| e.id == job.item.id) && !job.task.is_finished()
            {
                self.upcoming.push(job);
            } else {
                job.task.abort();
            }
        }
    }

    fn finish(&mut self, completed: bool) {
        let Some(e) = self.current.take() else { return };
        let played = e.heard + self.playback.heard();
        if completed || played > 5. {
            self.fails = 0;
        }
        let ok = completed || played >= REFUND_BEFORE;
        self.answer(
            &e,
            ok,
            if ok {
                ""
            } else {
                "пропущен стримером"
            },
        );
        if !matches!(e.origin, Origin::Replay) {
            if self.previous.len() == 50 {
                self.previous.pop_front();
            }
            self.previous.push_back(e);
        }
        self.interrupt(0.);
    }

    fn failed(&mut self, reason: &str) {
        let Some(e) = self.current.take() else { return };
        self.interrupt(0.);
        if matches!(e.origin, Origin::Order(_)) {
            self.answer(&e, false, reason);
        } else {
            self.notice(format!(
                "Не играет «{}»: {reason}",
                string(&e.meta, "title")
            ));
            self.fails += 1;
            let limit = self
                .lib
                .peek()
                .map_or(3, |(p, _)| p.tracks.len().min(3) as u8);
            if self.fails >= limit && self.orders.is_empty() {
                self.paused = true;
                self.fails = 0;
                self.notice(
                    "Не удалось открыть треки. Плейлист на паузе. Проверьте ссылки и подключение",
                );
            }
        }
    }
    fn requeue(&mut self, at: f64) {
        if let Some(mut e) = self.current.take() {
            e.heard += self.playback.heard();
            match &e.origin {
                Origin::Order(_) => self.orders.push_front(e),
                Origin::Playlist(pid) => {
                    if let Some(index) = self.lib.find(pid, e.url()) {
                        self.lib.set_pos(pid, index);
                        self.resume = Some((e, if at > 3. { at - 1. } else { 0. }));
                    }
                }
                Origin::Replay => {}
            }
        }
    }
    fn play_now(&mut self, id: u64) {
        if let Some(i) = self.orders.iter().position(|e| e.id == id) {
            let next = self.orders.remove(i).unwrap();
            self.requeue(self.elapsed());
            self.paused = false;
            self.select_entry(next, 0.);
        }
    }
    fn back(&mut self) {
        if self.current.is_some() && (self.elapsed() > 3. || self.previous.is_empty()) {
            self.interrupt(0.);
        } else if let Some(mut item) = self.previous.pop_back() {
            self.requeue(0.);
            item.origin = Origin::Replay;
            item.id = self.id();
            self.paused = false;
            self.select_entry(item, 0.);
        }
    }
    fn play_at(&mut self, pid: &str, index: usize) {
        let Some(next) = self.playlist_entry(pid, index) else {
            return;
        };
        self.lib.select(pid);
        if matches!(
            self.current.as_ref().map(|e| &e.origin),
            Some(Origin::Order(_))
        ) {
            self.requeue(0.);
        } else {
            self.finish(false);
        }
        self.resume = None;
        self.paused = false;
        self.select_entry(next, 0.);
    }

    pub fn command(&mut self, d: &Value) -> Option<Value> {
        let cmd = string(d, "cmd");
        let id = d["eid"].as_u64().unwrap_or_default();
        let name = string(d, "name");
        let pid = if string(d, "id").is_empty() {
            self.lib.active.clone()
        } else {
            string(d, "id").to_owned()
        };
        let mut result = json!({});
        // Keep old clients working, but never play a stale row index if a URL was supplied.
        let track_index = |field: &str| match d["url"].as_str() {
            Some(url) => self.lib.find(&pid, url),
            None => d[field].as_u64().map(|n| n as usize),
        };
        match cmd {
            "pause" => {
                self.paused = !self.paused;
                self.fails = 0;
                self.interrupt(self.elapsed());
            }
            "seek" => {
                if let Some(e) = &self.current {
                    let t = d["t"].as_f64()?.max(0.);
                    self.interrupt(if e.duration() > 0. {
                        t.min((e.duration() - 0.5).max(0.))
                    } else {
                        t
                    });
                }
            }
            "skip" | "ban" => {
                if cmd == "ban"
                    && let Some(e) = &self.current
                {
                    let url = json!(e.url());
                    let title = string(&e.meta, "title").to_owned();
                    if let Some(list) = self.s["blacklist"].as_array_mut()
                        && !list.contains(&url)
                    {
                        list.push(url);
                        if let Err(err) = self.try_save_settings() {
                            self.s["blacklist"].as_array_mut().unwrap().pop();
                            return Some(json!({"error": format!("{err:#}")}));
                        }
                        self.lib.rev += 1;
                    }
                    self.notice(format!("«{title}» в чёрном списке"));
                }
                self.finish(false);
                self.paused = false;
                self.wake();
            }
            "back" => self.back(),
            "play_now" => self.play_now(id),
            "like" => {
                if let Some(e) = &self.current {
                    result = self.lib.keep(&e.meta, name);
                }
            }
            "hist_like" => {
                result = if let Some(item) = self.log.iter().find(|x| x["id"] == d["hid"]) {
                    self.lib.keep(item, name)
                } else {
                    json!({"error":"Нет в истории"})
                }
            }
            "q_move" | "remove" => {
                if let Some(i) = self.orders.iter().position(|e| e.id == id) {
                    if cmd == "remove" {
                        let o = self.orders.remove(i).unwrap();
                        self.answer(&o, false, "убран из очереди");
                    } else {
                        let to = d["to"].as_u64()? as usize;
                        if to < self.orders.len() {
                            let item = self.orders.remove(i).unwrap();
                            self.orders.insert(to, item);
                        }
                    }
                }
            }
            "pl_move" => {
                let Some(from) = track_index("from") else {
                    return Some(json!({"error":"Трек уже удалён из плейлиста"}));
                };
                let url = self
                    .current
                    .as_ref()
                    .filter(|e| matches!(&e.origin,Origin::Playlist(p) if p==&pid))
                    .map(Entry::url)
                    .unwrap_or_default();
                self.lib
                    .move_track(&pid, from, d["to"].as_u64()? as usize, url);
            }
            "pl_play" => {
                let Some(index) = track_index("index") else {
                    return Some(json!({"error":"Трек уже удалён из плейлиста"}));
                };
                self.play_at(&pid, index);
            }
            _ => return None,
        }
        Some(result)
    }

    pub fn levels(&self) -> Vec<f32> {
        if self.playback.live() {
            self.playback.levels()
        } else {
            vec![]
        }
    }

    pub fn clip(&self, eid: u64, seek: f64) -> Option<tokio::process::Child> {
        let cur = self.current.as_ref()?;
        if self.paused || cur.id != eid || !seek.is_finite() {
            return None;
        }
        clip(cur.track()?, seek)
    }

    pub fn snapshot(&self) -> Value {
        let now = self.current.as_ref().map(|e| {
            let mut view = e.view();
            let track = e.track();
            let live = self.playback.live();
            let name = match &e.origin {
                Origin::Playlist(p) => self.lib.get(p).map(|p| p.name.as_str()).unwrap_or_default(),
                _ => "",
            };
            view["kind"] = json!(e.kind());
            view["url"] = json!(e.url());
            view["site"] = json!(track.map(|t| t.site.as_str()).unwrap_or_default());
            view["elapsed"] = json!(self.elapsed());
            view["playing"] = json!(live);
            view["loading"] = json!(!self.paused && !live);
            view["playlist"] = json!(name);
            view["clip"] = json!(track.is_some_and(|t| t.video.is_some()));
            let liked = match self.like_cache.get() {
                Some((id, rev, value)) if id == e.id && rev == self.lib.rev => value,
                _ => {
                    let value = self.lib.liked(e.url());
                    self.like_cache.set(Some((e.id, self.lib.rev, value)));
                    value
                }
            };
            view["liked"] = json!(liked);
            view["session"] = json!(self.session);
            view
        });
        let next = self
            .lib
            .peek()
            .map(|(p, i)| string(&p.tracks[i], "title"))
            .unwrap_or_default();
        let queue: Vec<_> = self.orders.iter().map(Entry::view).collect();
        json!({"instance":self.instance,"now":now,"paused":self.paused,"added":self.added,"hist":self.log_rev,
            "queue":queue,"next":next,"notices":self.notices,"rev":self.lib.rev,"active":self.lib.active,
            "volume_self":self.s["volume_self"],"volume_stream":self.s["volume_stream"],
            "stream_device":!string(&self.s,"device_stream").is_empty(),"widget":self.s["widget_mode"],"expand":self.s["widget_expand"]})
    }
}

pub async fn order(inner: Shared, oid: String, user: String, text: String) {
    let (settings, imminent) = {
        let e = inner.lock();
        (e.s.clone(), !e.paused && e.orders.len() < LOOKAHEAD)
    };
    let result = music::vet(&text, &settings, imminent).await;
    let mut engine = inner.lock();
    let item = result.and_then(|(m, track)| match store::banned(&engine.s, &m) {
        Some(reason) => Err(anyhow::anyhow!(reason)),
        None => Ok((m, track)),
    });
    let (meta, track) = match item {
        Ok(m) => m,
        Err(err) => {
            let reason = err.to_string();
            let e = engine.entry(Origin::Order(oid.clone()), json!({"title":text}), user);
            engine.record("refused", &e, &reason);
            engine.save_history();
            let _ = engine.reply.send((oid, false));
            engine.notice(format!("Заказ от {} не принят: {reason}", e.user));
            return;
        }
    };
    let e = engine.entry(Origin::Order(oid), meta, user);
    if let Some(track) = track {
        let _ = e.ready.set(Ok(Arc::new(track)));
    }
    let id = e.id;
    engine.added = json!({"id":id,"title":e.meta["title"],"artist":e.meta["artist"],"user":e.user,"thumbnail":e.meta["thumbnail"]});
    engine.orders.push_back(e);
    if engine.s["orders_first"] == true
        && !engine.paused
        && engine
            .current
            .as_ref()
            .is_some_and(|e| !matches!(e.origin, Origin::Order(_)))
    {
        engine.play_now(id);
    }
    engine.wake();
}

enum Failure {
    Rejected(String),
    StreamDevice(String),
    Stream(anyhow::Error),
}

impl Engine {
    fn retry(&mut self, attempt: u8, error: &anyhow::Error) -> bool {
        let pos = self.elapsed();
        let heard = self.playback.heard();
        crate::log(format!(
            "Сеанс {}: {pos:.3} с, попытка {}: {error}",
            self.session,
            attempt + 1
        ));
        let Some(e) = &mut self.current else {
            return false;
        };
        self.position = pos;
        self.playback = Playback::new();
        e.heard += heard;
        if attempt < RETRIES && !error.is::<music::Unavailable>() {
            if attempt == 0 && pos > 0. {
                self.notice(format!(
                    "Звук прервался на {pos:.1} с. Восстанавливаю воспроизведение"
                ));
            }
            return true;
        }
        if pos > 0. || e.heard > 0. {
            if self.cache.file(&e.audio_key()).is_none() {
                e.ready = Ready::default();
            }
            self.paused = true;
            self.notice(format!("Не удалось продолжить с {pos:.1} с. Нажмите ▶ для повтора или пропустите трек. {error}"));
        } else {
            self.failed(&error.to_string());
        }
        false
    }
}

async fn attempt(
    inner: &Shared,
    generation: u64,
    item: Entry,
    last_try: bool,
) -> std::result::Result<(), Failure> {
    let (cache, settings, at_start) = {
        let e = inner.lock();
        (e.cache.clone(), e.s.clone(), e.position == 0.)
    };
    // A verified local file is sufficient even when the catalogue is offline.
    let cached = cache.file(&item.audio_key());
    let track = if let Some(c) = &cached {
        let _ = item.ready.set(Ok(c.track.clone()));
        c.track.clone()
    } else {
        let mode = if !at_start || item.heard > 0. {
            Lookup::Recover
        } else if last_try {
            Lookup::Alternate
        } else {
            Lookup::Start
        };
        item.resolve(&settings, mode)
            .await
            .map_err(Failure::Stream)?
    };
    let key = item.audio_key();
    let cached = cached.or_else(|| cache.file(&key));
    let (expected, playback, seek) = {
        let mut engine = inner.lock();
        if engine.generation != generation {
            return Ok(());
        }
        let alternate = track.site == "soundcloud.com"
            && (music::fallback::youtube(item.url()) || item.meta["from_youtube"] == true);
        if alternate {
            if let Some(reason) = store::banned(&engine.s, &item.meta) {
                return Err(Failure::Rejected(reason));
            }
            music::fallback::recheck(&track, &engine.s, matches!(item.origin, Origin::Order(_)))
                .map_err(|err| Failure::Rejected(err.to_string()))?;
            if item.alternative.is_none() {
                engine.notice("YouTube недоступен. Нашёл этот трек на SoundCloud");
            }
        }
        let current = engine.current.as_mut().unwrap();
        if alternate {
            current.alternative = Some(string(&track.meta, "url").to_owned());
        }
        current.fill(&track);
        if current.duration() <= 0.
            && let Some(c) = &cached
        {
            current.meta["duration"] = json!(c.seconds);
        }
        let expected = current.duration();
        if let Some(reason) = store::banned(&engine.s, &engine.current.as_ref().unwrap().meta) {
            return Err(Failure::Rejected(reason));
        }
        engine.session += 1;
        engine.sync_volume();
        if matches!(item.origin, Origin::Order(_)) && !string(&settings, "device_stream").is_empty()
        {
            engine.playback.require_stream();
        }
        (expected, engine.playback.clone(), engine.position)
    };
    cache.fetch(
        key.clone(),
        track.clone(),
        expected,
        settings["normalize"] == true,
    );
    let gain = if settings["normalize"] == true {
        cache.gain(&key)
    } else {
        0.
    };
    let source = Source {
        track,
        local: cached.map(|c| c.path),
        gain,
        expected,
    };
    let notify = inner.clone();
    let result = source
        .play(seek, playback.clone(), &settings, move |text| {
            notify.lock().notice(text)
        })
        .await;
    if let Err(err) = result {
        if err.is::<crate::audio::StreamUnavailable>() {
            return Err(Failure::StreamDevice(err.to_string()));
        }
        if source.local.is_some() {
            cache.invalidate(&key);
        }
        return Err(Failure::Stream(err));
    }
    if expected <= 0. {
        // Check a separate download, or ask the catalogue again when the cache
        // has not finished. Never advance on an uncorroborated end of stream.
        let duration = if let Some(c) = cache.file(&key) {
            c.seconds
        } else {
            music::meta(item.url(), string(&settings, "music_proxy"))
                .await
                .map_err(Failure::Stream)?["duration"]
                .as_f64()
                .unwrap_or_default()
        };
        if duration <= 0. {
            return Err(Failure::Stream(anyhow::anyhow!(
                "Площадка не подтвердила длительность трека"
            )));
        }
        let end = seek + playback.played();
        crate::media::check_duration(end, duration).map_err(Failure::Stream)?;
        // A shorter, otherwise successful background copy must never replace
        // the longer audio we just heard on the next play.
        if crate::media::check_duration(duration, end).is_err() {
            cache.invalidate(&key);
        }
    }
    Ok(())
}

async fn play_current(inner: &Shared, generation: u64) {
    for number in 0..=RETRIES {
        if number > 0 {
            sleep(Duration::from_millis(if number == 1 { 350 } else { 1200 })).await;
        }
        let item = {
            let mut e = inner.lock();
            if e.generation != generation {
                return;
            }
            // The cache may have finished during the retry delay. Keep its stream
            // metadata for offline playback. Otherwise obtain a fresh signed URL.
            if number > 0
                && e.cache
                    .file(&e.current.as_ref().unwrap().audio_key())
                    .is_none()
            {
                e.current.as_mut().unwrap().ready = Ready::default();
            }
            e.current.clone().unwrap()
        };
        let outcome = attempt(inner, generation, item, number == RETRIES).await;
        {
            let mut e = inner.lock();
            if e.generation != generation {
                return;
            }
            match outcome {
                Ok(()) => e.finish(true),
                Err(Failure::Rejected(reason)) => e.failed(&reason),
                Err(Failure::StreamDevice(error)) => {
                    let pos = e.position + e.playback.heard();
                    e.paused = true;
                    e.interrupt(pos);
                    e.notice(format!(
                        "{error}. Заказ на паузе. Проверьте выход «На стрим» и нажмите ▶"
                    ));
                }
                Err(Failure::Stream(error)) => {
                    if e.retry(number, &error) {
                        continue;
                    }
                }
            }
        }
        return;
    }
}

pub async fn run(inner: Shared) {
    let changed = inner.lock().changed.clone();
    loop {
        let generation = {
            let mut e = inner.lock();
            if !e.paused && e.current.is_none() {
                e.take_next();
            }
            if !e.paused {
                e.prefetch_next();
            }
            (!e.paused && e.current.is_some()).then_some(e.generation)
        };
        let Some(generation) = generation else {
            changed.notified().await;
            continue;
        };
        let play = play_current(&inner, generation);
        tokio::pin!(play);
        loop {
            tokio::select! {
                biased;
                _=changed.notified()=>{
                    let mut e = inner.lock();
                    if e.generation != generation {break}
                    e.prefetch_next();
                },
                _=&mut play=>break,
            }
        }
    }
}
#[cfg(test)]
mod tests;
