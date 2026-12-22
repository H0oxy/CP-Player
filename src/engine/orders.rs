//! Separate reservation, parallel catalogue work and ordered queue insertion.
use super::*;
use music::timing;

const VALIDATION_BUDGET: Duration = Duration::from_secs(25);
const METADATA_TTL: Duration = Duration::from_secs(300);
const STREAM_TTL: Duration = Duration::from_secs(30);
type Accepted = (Value, Option<Arc<Track>>);
pub type Validation = Result<Accepted>;

// Only concurrent, identical checks share catalogue work. The reservation,
// rule check at insertion and Twitch decision still belong to each viewer.
pub(super) struct Check {
    query: String,
    settings: Value,
    imminent: bool,
    result: OnceCell<Result<Accepted, String>>,
}

impl Check {
    async fn lookup(&self, text: &str) -> Validation {
        self.result
            .get_or_init(|| async {
                music::vet(text, &self.settings, self.imminent)
                    .await
                    .map(|(meta, track)| (meta, track.map(Arc::new)))
                    .map_err(|e| e.to_string())
            })
            .await
            .clone()
            .map_err(anyhow::Error::msg)
    }
}

impl Entry {
    pub(super) fn trace(&self) -> Option<(u64, Instant)> {
        self.received.map(|time| (self.id, time))
    }
    fn matches_order(&self, oid: &str) -> bool {
        matches!(&self.origin,Origin::Order(id) if id==oid)
    }
}

impl Engine {
    pub fn order_count(&self) -> usize {
        self.checking.len()
            + self
                .orders
                .iter()
                .chain(&self.current)
                .filter(|e| matches!(e.origin, Origin::Order(_)))
                .count()
    }

    pub(super) fn event(&mut self, entry: &Entry, status: &str) {
        let mut data = json!({"id":entry.id,"status":status,"user":entry.user});
        if status == "accepted" {
            for field in ["title", "artist", "thumbnail"] {
                data[field] = entry.meta[field].clone();
            }
            self.added = data.clone();
        }
        self.events.send(data);
    }

    pub fn widget_shown(&self, instance: u32, id: u64, status: &str) {
        if self.instance == instance && matches!(status, "received" | "accepted" | "rejected") {
            timing(
                self.traces.iter().find(|(k, _)| *k == id).copied(),
                &format!("widget_{status}"),
            );
        }
    }

    #[cfg(test)]
    pub fn received(&mut self, oid: &str, user: &str, text: &str) {
        self.receive_twitch(oid, user, text, None);
    }

    pub fn receive_twitch(
        &mut self,
        oid: &str,
        user: &str,
        text: &str,
        reward: Option<crate::twitch::Reward>,
    ) {
        if self.checking.contains_key(oid)
            || self
                .orders
                .iter()
                .chain(&self.current)
                .any(|e| e.matches_order(oid))
        {
            return;
        }
        let mut item = self.entry(
            Origin::Order(oid.to_owned()),
            json!({"title":text}),
            user.into(),
        );
        let start = Instant::now();
        item.reward = reward;
        item.received = Some(start);
        if self.traces.len() >= 256 {
            self.traces.pop_front();
        }
        self.traces.push_back((item.id, start));
        timing(item.trace(), "received");
        // A redemption is still an unverified query. Keep the playing song
        // on screen until we can show the final track or a decline.
        self.checking.insert(oid.into(), item);
    }

    pub fn external_status(&mut self, oid: &str, played: bool) {
        if played {
            // A reward with auto-fulfilment still gets music, but can no
            // longer be refunded, even when the song fails validation.
            if let Some(item) = self
                .checking
                .get_mut(oid)
                .into_iter()
                .chain(self.orders.iter_mut())
                .chain(&mut self.current)
                .find(|e| e.matches_order(oid))
            {
                if !item.fulfilled {
                    item.fulfilled = true;
                    self.notice(crate::i18n::text(
                        "Twitch уже отметил заказ выполненным. Вернуть баллы нельзя",
                        "Twitch has already marked the request as fulfilled. Points cannot be refunded",
                    ));
                }
                return;
            }
        } else {
            let removed = if let Some(item) = self.checking.remove(oid) {
                Some(item)
            } else if let Some(i) = self.orders.iter().position(|e| e.matches_order(oid)) {
                self.orders.remove(i)
            } else if self.current.as_ref().is_some_and(|e| e.matches_order(oid)) {
                self.interrupt(0.);
                self.current.take()
            } else {
                None
            };
            if let Some(item) = removed {
                self.event(&item, "rejected");
                self.record(
                    "refund",
                    &item,
                    crate::i18n::text("Заказ отменён в Twitch", "Request canceled on Twitch"),
                );
                self.wake();
            }
        }
        self.confirm_order(oid, played);
    }

    pub fn reject_order(&mut self, oid: &str, reason: &str) {
        let Some(item) = self.checking.remove(oid) else {
            return;
        };
        self.event(&item, "rejected");
        self.record("refused", &item, reason);
        self.save_history();
        if !item.fulfilled {
            let _ = self.reply.send((oid.into(), false));
        }
        timing(item.trace(), "rejected");
        self.notice(crate::tr!(
            "Заказ от {} не принят: {reason}",
            "Request from {} rejected: {reason}",
            item.user
        ));
    }

    pub fn commit_order(&mut self, oid: String, text: String, result: Validation) {
        // Cancellation, logout or a duplicate result can win the race.
        if !self.checking.contains_key(&oid) {
            return;
        }
        let checked = result.and_then(|(meta, track)| {
            self.check_viewer(&self.checking[&oid])?;
            music::recheck(&text, &meta, &self.s)?;
            Ok((meta, track))
        });
        let (meta, track) = match checked {
            Ok(valid) => valid,
            Err(err) => {
                self.reject_order(&oid, &err.to_string());
                return;
            }
        };
        let item = self.checking.remove(&oid).unwrap();
        self.queue_validated(item, &text, meta, track);
    }

    fn queue_validated(
        &mut self,
        mut item: Entry,
        text: &str,
        meta: Value,
        track: Option<Arc<Track>>,
    ) {
        item.meta = meta;
        if let Some(t) = track
            && t.proxy == string(&self.s, "music_proxy")
        {
            if t.meta["repeatable"] == true
                && music::fallback::youtube(item.url())
                && item.meta["from_youtube"] != true
            {
                item.search = music::query(text, &self.s)
                    .ok()
                    .filter(|q| q.starts_with("ytsearch1:"));
            }
            let _ = item.ready.set(Ok(t));
        }
        // A direct stream may omit the artwork already displayed in the
        // poster stack. Only reuse a cover for the very same recording.
        if string(&item.meta, "thumbnail").is_empty()
            && !item.url().is_empty()
            && let Some(saved) = self
                .current
                .iter()
                .chain(self.upcoming.iter().map(|job| &job.item))
                .map(|entry| &entry.meta)
                .chain(self.lib.upcoming())
                .find(|meta| {
                    string(meta, "url") == item.url()
                        && Self::is_cover_url(string(meta, "thumbnail"))
                })
        {
            item.meta["thumbnail"] = saved["thumbnail"].clone();
        }
        timing(item.trace(), "queued");
        self.event(&item, "accepted");
        let at = if matches!(item.origin, Origin::Donation(_))
            && self.s["donation_rules"]["priority"] != false
        {
            self.orders
                .iter()
                .rposition(|e| matches!(e.origin, Origin::Donation(_)))
                .map_or(0, |i| i + 1)
        } else {
            self.personal_start()
        };
        self.orders.insert(at, item);
        self.wake();
    }

    fn check_for(&mut self, query: String) -> Arc<Check> {
        let imminent = !self.paused && self.personal_start() < self.prefetch_count();
        self.checks.retain(|c| c.strong_count() > 0);
        if let Some(check) = self
            .checks
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .find(|c| c.query == query && c.imminent == imminent && c.settings == self.s)
        {
            return check;
        }
        let check = Arc::new(Check {
            query,
            settings: self.s.clone(),
            imminent,
            result: OnceCell::new(),
        });
        self.checks.push(Arc::downgrade(&check));
        check
    }

    fn repeat(&self, query: &str, text: &str) -> Option<Accepted> {
        // A previous text search can identify a recording, never authorize it.
        // Reuse only a fresh result for the exact query and the same route.
        let key = if query.starts_with("ytsearch1:") {
            let item = self
                .orders
                .iter()
                .rev()
                .chain(&self.current)
                .chain(self.previous.iter().rev())
                .find(|e| e.search.as_deref() == Some(query))?;
            let track = item.track()?;
            if track.proxy != string(&self.s, "music_proxy")
                || track.checked.elapsed() > METADATA_TTL
                || item.alternative.is_some()
            {
                return None;
            }
            item.key()
        } else {
            url_key(query)
        };
        let (track, seconds) = self.recent_track(&key)?;
        let mut meta = track.meta.clone();
        // Keep the catalogue duration if it is more restrictive.
        let duration = meta["duration"].as_f64().unwrap_or_default().max(seconds);
        meta["duration"] = json!(duration);
        music::recheck(text, &meta, &self.s).ok()?;
        Some((meta, Some(track)))
    }

    fn recent_track(&self, key: &str) -> Option<(Arc<Track>, f64)> {
        let eligible =
            |t: &Track| t.meta["repeatable"] == true && url_key(string(&t.meta, "url")) == key;
        if let Some(cached) = self.cache.file(key) {
            if !eligible(&cached.track)
                || cached.track.checked.elapsed() > METADATA_TTL
                || !cached.path.is_file()
            {
                return None;
            }
            Some((cached.track, cached.seconds))
        } else {
            // A second viewer can request a song while its verified catalogue
            // stream is already in use but its cache download is unfinished.
            let track = self
                .current
                .iter()
                .chain(&self.orders)
                .chain(self.upcoming.iter().map(|j| &j.item))
                .chain(self.resume.iter().map(|(item, _)| item))
                .filter_map(Entry::track)
                .find(|t| {
                    t.checked.elapsed() <= STREAM_TTL
                        && t.proxy == string(&self.s, "music_proxy")
                        && eligible(t)
                })?;
            Some((track.clone(), 0.))
        }
    }
}

// A pasted watch link refers to one video even when it also carries a mix.
// Resolve its public metadata and stream together. A playlist import, stale
// search result or non-video link must never take this path.
pub async fn queue_video(inner: &Shared, source: &str) -> Option<Value> {
    let key = url_key(source);
    let video_id = key.strip_prefix("yt:")?;
    let proxy = {
        let mut e = inner.lock();
        if let Some(reason) = store::banned(&e.s, &json!({"url":source})) {
            return Some(json!({"error":reason}));
        }
        if let Some((track, _)) = e.recent_track(&key) {
            return Some(e.enqueue_resolved(track));
        }
        // A pasted library recording is equivalent to adding the saved
        // row in the dock. The ID check avoids parsing thousands of URLs.
        if let Some(meta) = e
            .lib
            .lists
            .iter()
            .flat_map(|list| list.tracks.iter())
            .find(|meta| {
                let url = string(meta, "url");
                url.contains(video_id) && url_key(url) == key && !string(meta, "title").is_empty()
            })
            .cloned()
        {
            return Some(e.enqueue_manual(meta));
        }
        // Far-away requests would sit on expiring links. Let the usual
        // metadata import handle them until they enter the lookahead.
        if e.paused || e.orders.len() >= e.prefetch_count() {
            return None;
        }
        string(&e.s, "music_proxy").to_owned()
    };
    let track = match music::URGENT
        .scope(None, music::resolve(source, &proxy))
        .await
    {
        Ok(track) => track,
        // A second catalogue lookup can take another 90 s during an outage.
        Err(err) if music::connection_lost(&err) => return Some(json!({"error":err.to_string()})),
        Err(_) => return None,
    };
    if url_key(string(&track.meta, "url")) != key {
        return None;
    }
    let mut e = inner.lock();
    if let Err(err) = music::allow(source, &e.s) {
        return Some(json!({"error":err.to_string()}));
    }
    if let Some(reason) = store::banned(&e.s, &json!({"url":source})) {
        return Some(json!({"error":reason}));
    }
    Some(e.enqueue_resolved(Arc::new(track)))
}

// A local rehearsal uses the same checks, widget events and queue priority,
// but never owns a redemption ID, a history decision or a Twitch reply.
pub async fn test_order(inner: Shared, text: String) -> Result<()> {
    local_request(
        inner,
        text,
        crate::i18n::text("Тест", "Test").into(),
        Origin::Test,
    )
    .await
}

pub async fn donation(
    inner: Shared,
    text: String,
    user: String,
    label: String,
    test: bool,
) -> Result<()> {
    local_request(
        inner,
        text,
        user,
        Origin::Donation(Donation { label, test }),
    )
    .await
}

impl Engine {
    // Called after the playback task and the donation worker stop. A
    // selection borrows a queued entry, so it must not be recorded twice.
    pub(crate) fn interrupt_donations(&mut self, waiting: Vec<crate::donations::Request>) {
        let mut unfinished = Vec::new();
        if let Some(item) = self
            .current
            .take_if(|e| matches!(e.origin, Origin::Donation(_)))
        {
            unfinished.push(item);
        }
        for item in std::mem::take(&mut self.orders) {
            if matches!(item.origin, Origin::Donation(_)) {
                unfinished.push(item);
            } else {
                self.orders.push_back(item);
            }
        }
        for r in waiting {
            unfinished.push(self.entry(
                Origin::Donation(Donation {
                    label: r.label,
                    test: r.test,
                }),
                json!({"title": r.query}),
                r.user,
            ));
        }
        if unfinished.is_empty() {
            return;
        }
        for item in unfinished {
            self.record(
                "interrupted",
                &item,
                crate::i18n::text("Плеер закрыт", "Player closed"),
            );
        }
        self.save_history();
    }
}

fn check_donation(settings: &Value, donation: &Donation) -> Result<()> {
    anyhow::ensure!(
        settings["donation_rules"]["enabled"] == true,
        crate::i18n::text(
            "Заказы за донаты отключены",
            "Donation requests are disabled"
        )
    );
    anyhow::ensure!(
        !donation.test || settings["donation_rules"]["donatex_tests"] == true,
        crate::i18n::text(
            "Приём тестовых донатов DonateX выключен",
            "DonateX test donations are disabled"
        )
    );
    Ok(())
}

async fn local_request(inner: Shared, text: String, user: String, origin: Origin) -> Result<()> {
    let item = {
        let mut e = inner.lock();
        if matches!(origin, Origin::Test) {
            anyhow::ensure!(
                !e.manual_full(),
                crate::i18n::text("Очередь заполнена", "The queue is full")
            );
        }
        let item = e.entry(origin, json!({"title":text}), user);
        if let Origin::Donation(donation) = &item.origin
            && let Err(error) = check_donation(&e.s, donation).and_then(|_| e.check_viewer(&item))
        {
            // The payment was already accepted before the settings changed.
            e.record("refused", &item, &error.to_string());
            e.save_history();
            return Err(error);
        }
        e.event(&item, "received");
        item
    };
    let chosen = {
        let e = inner.lock();
        if matches!(item.origin, Origin::Donation(_) | Origin::Test)
            && roulette_trigger(&e.s, &text, "donations")
        {
            e.spin()
        } else {
            Ok(text)
        }
    };
    let (text, result) = match chosen {
        Ok(text) => {
            let result = check_request(inner.clone(), None, &text).await;
            (text, result)
        }
        Err(e) => (String::new(), Err(e)),
    };
    let mut e = inner.lock();
    let result = result.and_then(|(meta, track)| {
        if matches!(item.origin, Origin::Test) {
            anyhow::ensure!(
                !e.manual_full(),
                crate::i18n::text("Очередь заполнена", "The queue is full")
            );
        } else if let Origin::Donation(donation) = &item.origin {
            check_donation(&e.s, donation)?;
            e.check_viewer(&item)?;
        }
        music::recheck(&text, &meta, &e.s)?;
        Ok((meta, track))
    });
    match result {
        Ok((meta, track)) => e.queue_validated(item, &text, meta, track),
        Err(err) => {
            e.event(&item, "rejected");
            if matches!(item.origin, Origin::Donation(_)) {
                e.record("refused", &item, &err.to_string());
                e.save_history();
            }
            return Err(err);
        }
    }
    Ok(())
}

pub async fn validate(inner: Shared, oid: String, text: String) -> Validation {
    check_request(inner, Some(&oid), &text).await
}

async fn check_request(inner: Shared, oid: Option<&str>, text: &str) -> Validation {
    let (check, trace) = {
        let mut e = inner.lock();
        let trace = match oid {
            Some(id) => e
                .checking
                .get(id)
                .context(crate::i18n::text("Заказ отменён", "Request canceled"))?
                .trace(),
            None => None,
        };
        timing(trace, "validation_start");
        let query = music::query(text, &e.s)?;
        if let Some(reason) = store::banned(&e.s, &json!({"url":query})) {
            anyhow::bail!(reason);
        }
        if let Some(repeat) = e.repeat(&query, text) {
            timing(trace, "repeat_hit");
            timing(trace, "validation_end");
            return Ok(repeat);
        }
        (e.check_for(query), trace)
    };
    let lookup = music::URGENT.scope(trace, check.lookup(text));
    let result = tokio::time::timeout(VALIDATION_BUDGET, lookup).await;
    timing(trace, "validation_end");
    result.context(crate::i18n::text(
        "Время проверки заказа истекло (25 с)",
        "Request verification timed out (25 s)",
    ))?
}

#[cfg(test)]
pub async fn order(inner: Shared, oid: String, user: String, text: String) {
    inner.lock().received(&oid, &user, &text);
    let result = validate(inner.clone(), oid.clone(), text.clone()).await;
    inner.lock().commit_order(oid, text, result);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_cancels_an_inflight_donation_lookup_without_losing_the_request() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let hub = &app.donations;
        let token = "local-test-key-outside-of-settings-012345";
        hub.configure(&json!({"action":"connect","provider":"local","token":token}))
            .unwrap();
        let check = {
            let mut e = app.inner.lock();
            e.s["donation_rules"] = json!({"enabled":true,"priority":true,"mode":"message","command":"",
                "ranges":[{"currency":"RUB","min":"1","max":""}]});
            let query = music::query("Song", &e.s).unwrap();
            e.check_for(query)
        };
        // Occupy the shared lookup without ever contacting a catalogue.
        let hold = check.result.get_or_init(std::future::pending);
        tokio::pin!(hold);
        assert!(futures_util::poll!(&mut hold).is_pending());
        let data =
            json!({"id":"one","currency":"RUB","amount":10,"username":"Listener","message":"Song"});
        let auth = format!("Bearer {token}");
        let worker = hub.start();
        assert_eq!(hub.local(&auth, &data).unwrap()["accepted"], true);
        tokio::time::timeout(Duration::from_secs(2), async {
            while Arc::strong_count(&check) == 1 {
                tokio::task::yield_now().await;
            }
            hub.shutdown(worker).await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(Arc::strong_count(&check), 1);
        let history = app.inner.lock().history();
        assert_eq!(history["items"].as_array().unwrap().len(), 1);
        assert_eq!(history["items"][0]["status"], "interrupted");
        assert_eq!(history["items"][0]["user"], "Listener");
        assert_eq!(history["items"][0]["title"], "Song");
        assert_eq!(hub.local(&auth, &data).unwrap()["duplicate"], true);
    }

    #[tokio::test]
    async fn manual_watch_link_reuses_a_saved_song_offline_and_enforces_the_stop_list() {
        use futures_util::FutureExt;
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let meta = json!({"title":"Saved song","duration":180.,"url":"https://www.youtube.com/watch?v=abcdef12345"});
        {
            let mut e = app.inner.lock();
            let pid = e.lib.active.clone();
            e.lib.add(
                &pid,
                vec![
                    json!({"url":"https://example.test/abcdef12345","title":"Other"}),
                    meta.clone(),
                ],
            );
        }
        let add = || {
            queue_video(
                &app.inner,
                "https://youtu.be/abcdef12345?list=RDMMabcdef12345",
            )
            .now_or_never()
            .unwrap()
            .unwrap()
        };
        assert_eq!(add(), json!({}));
        {
            let mut e = app.inner.lock();
            assert_eq!(e.orders[0].meta, meta);
            assert!(e.orders[0].track().is_none());
            e.s["blacklist"] = json!(["Saved song"]);
        }
        assert!(add()["error"].is_string());
        assert_eq!(app.inner.lock().orders.len(), 1);
    }

    #[tokio::test]
    async fn pasted_video_reuses_the_watch_link_without_importing_the_mix() {
        use futures_util::FutureExt;
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let url = "https://www.youtube.com/watch?v=abcdef12345";
        let link = "https://youtu.be/abcdef12345?list=RDMMabcdef12345";
        let t = Arc::new(Track {
            initial: None,
            secondary: None,
            checked: Instant::now(),
            meta: json!({"url":url,"title":"Test song","duration":180.,"repeatable":true}),
            site: "youtube.com".into(),
            audio: music::Stream {
                url: "https://cdn.test/a".into(),
                headers: String::new(),
            },
            video: None,
            proxy: String::new(),
        });
        let add = |page| queue_video(&app.inner, page).now_or_never().unwrap();
        app.inner.lock().enqueue_resolved(t.clone());
        assert_eq!(add(link), Some(json!({})));
        {
            let mut e = app.inner.lock();
            assert_eq!(e.orders.len(), 2);
            assert!(Arc::ptr_eq(e.orders[1].track().unwrap(), &t));
            assert_ne!(e.orders[0].id, e.orders[1].id);
            e.s["blacklist"] = json!(["Test song"]);
        }
        assert!(add(link).unwrap()["error"].is_string());
        assert!(add("https://www.youtube.com/playlist?list=abcdef12345").is_none());
        let mut e = app.inner.lock();
        assert_eq!(e.orders.len(), 2);
        e.s["music_proxy"] = json!("http://127.0.0.1:5000");
        e.paused = true;
        drop(e);
        assert!(add(link).is_none());
    }

    #[tokio::test]
    async fn text_repeat_reuses_only_an_exact_fresh_and_still_allowed_youtube_result() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let mut e = app.inner.lock();
        let url = "https://www.youtube.com/watch?v=abcdef12345";
        let text = "Artist   song";
        let q = "ytsearch1:Artist song";
        let meta =
            json!({"title":"Track","url":url,"duration":20.,"like_count":2,"repeatable":true});
        let t = Arc::new(Track {
            initial: None,
            secondary: None,
            checked: Instant::now(),
            meta: meta.clone(),
            site: "youtube.com".into(),
            audio: music::Stream {
                url: "https://cdn.test/audio".into(),
                headers: String::new(),
            },
            video: None,
            proxy: String::new(),
        });
        e.received("one", "a", text);
        e.commit_order("one".into(), text.into(), Ok((meta, Some(t.clone()))));
        assert_eq!(e.orders.len(), 1);
        assert_eq!(e.orders[0].user, "a");
        assert!(Arc::ptr_eq(
            &e.repeat(q, "Artist song").unwrap().1.unwrap(),
            &t
        ));
        assert!(
            e.repeat("ytsearch1:Artist song live", "Artist song live")
                .is_none()
        );
        assert!(!e.snapshot().to_string().contains("ytsearch1:"));
        e.s["music_proxy"] = json!("http://127.0.0.1:5000");
        assert!(e.repeat(q, text).is_none());
        e.s["music_proxy"] = json!("");
        e.s["music_min_likes"] = json!(3);
        assert!(e.repeat(q, text).is_none());
        e.s["music_min_likes"] = json!(0);
        e.s["blacklist"] = json!(["Track"]);
        assert!(e.repeat(q, text).is_none());
        e.s["blacklist"] = json!([]);
        let queued = e.orders.front_mut().unwrap();
        queued.alternative = Some("https://soundcloud.com/artist/song".into());
        assert!(e.repeat(q, text).is_none());
        e.orders[0].alternative = None;
        e.orders[0].ready = Ready::default();
        let mut old = Arc::try_unwrap(t).ok().unwrap();
        old.checked = Instant::now() - METADATA_TTL - Duration::from_secs(1);
        assert!(e.orders[0].ready.set(Ok(Arc::new(old))).is_ok());
        assert!(e.repeat(q, text).is_none());
    }

    #[tokio::test]
    async fn donatex_tests_recheck_stop_words_on_the_resolved_title() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let check = {
            let mut e = app.inner.lock();
            e.s["donation_rules"] = json!({"enabled":true, "donatex_tests":true});
            e.s["blacklist"] = json!(["Forbidden"]);
            e.check_for("ytsearch1:Song".into())
        };
        let meta = json!({"title":"Forbidden song", "url":"https://www.youtube.com/watch?v=abcdef12345", "duration":60.});
        assert!(check.result.set(Ok((meta, None))).is_ok());
        let order = || {
            donation(
                app.inner.clone(),
                "Song".into(),
                "Alice".into(),
                "Тест DonateX".into(),
                true,
            )
        };
        assert!(
            order()
                .await
                .unwrap_err()
                .to_string()
                .contains("чёрном списке")
        );
        app.inner.lock().s["donation_rules"]["donatex_tests"] = json!(false);
        assert!(order().await.unwrap_err().to_string().contains("выключен"));
        assert!(app.inner.lock().orders.is_empty());
    }

    #[test]
    fn viewer_requests_precede_a_personal_mix_without_interrupting_it() {
        for priority in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (app, mut replies) = crate::App::new(dir.path());
            let mut e = app.inner.lock();
            e.s["orders_first"] = json!(true);
            e.s["donation_rules"]["priority"] = json!(priority);
            for i in 0..50 {
                e.enqueue_manual(
                    json!({"title":format!("Song {i}"),"url":format!("https://example.test/{i}")}),
                );
            }
            e.take_next();
            let playing = e.current.as_ref().unwrap().id;
            assert!(e.check_for("viewer song".to_owned()).imminent);
            for origin in [
                Origin::Order("one".into()),
                Origin::Donation(Donation {
                    label: "DonateX".into(),
                    test: true,
                }),
                Origin::Test,
            ] {
                let item = e.entry(origin, Value::Null, "Viewer".into());
                e.queue_validated(
                    item,
                    "song",
                    json!({"title":"Song","url":"https://youtu.be/abcdefghijk"}),
                    None,
                );
            }
            let state = e.snapshot();
            assert_eq!(state["now"]["eid"], playing);
            assert!(e.immediate().is_none());
            let queued = state["queue"].as_array().unwrap();
            let personal = state["personal_queue"].as_array().unwrap();
            assert_eq!(queued.len(), 3);
            assert_eq!(queued[usize::from(!priority)]["donation_test"], true);
            assert_eq!(queued[usize::from(priority)]["kind"], "order");
            assert_eq!(queued[2]["kind"], "test");
            assert_eq!(personal.len(), 49);
            assert!(personal.iter().all(|row| row["kind"] == "manual"));
            let first = &queued[0]["eid"];
            let song = &personal[1]["eid"];
            for cmd in [
                json!({"cmd":"q_move","eid":song,"target":first}),
                json!({"cmd":"q_move","eid":first,"target":song,"after":true}),
                json!({"cmd":"q_move","eid":song,"to":0}),
            ] {
                assert!(e.command(&cmd).unwrap()["error"].is_string());
            }
            e.command(&json!({"cmd":"q_move","eid":song,"target":personal[0]["eid"]}));
            assert_eq!(e.snapshot()["personal_queue"][0]["eid"], *song);
            e.command(&json!({"cmd":"play_now","eid":song}));
            assert_eq!(e.snapshot()["personal_queue"][0]["eid"], playing);
            e.finish(true);
            e.take_next();
            assert_eq!(e.snapshot()["now"]["eid"], *first);
            assert!(replies.try_recv().is_err());
        }
    }

    #[test]
    fn paid_requests_wait_for_current_then_lead_fifo_without_points_or_refunds() {
        let dir = tempfile::tempdir().unwrap();
        let (app, mut replies) = crate::App::new(dir.path());
        let mut e = app.inner.lock();
        e.s["orders_first"] = json!(true);
        e.s["donation_rules"] = json!({"priority":true,"enabled":true});
        let current = e.entry(
            Origin::Order("now".into()),
            json!({"title":"current"}),
            "A".into(),
        );
        e.current = Some(current);
        for (i, origin) in [
            Origin::Order("one".into()),
            Origin::Donation(Donation {
                label: "DonateX".into(),
                test: false,
            }),
            Origin::Order("two".into()),
            Origin::Donation(Donation {
                label: "Donatty".into(),
                test: false,
            }),
        ]
        .into_iter()
        .enumerate()
        {
            let item = e.entry(origin, Value::Null, i.to_string());
            e.queue_validated(
                item,
                "song",
                json!({"title":"song","url":"https://youtu.be/abcdefghijk"}),
                None,
            );
        }
        assert_eq!(e.current.as_ref().unwrap().user, "A");
        assert!(e.immediate().is_none());
        assert_eq!(
            e.orders.iter().map(|t| t.user.as_str()).collect::<Vec<_>>(),
            ["1", "3", "0", "2"]
        );
        assert_eq!(e.orders[0].view()["refundable"], false);
        assert_eq!(e.order_count(), 3);
        e.cancel_orders();
        assert_eq!(e.orders.len(), 2);
        let before = e.pending_answers();
        let first = e.orders.pop_front().unwrap();
        e.answer(&first, false, "пропущен");
        let second = e.orders.pop_front().unwrap();
        e.answer(&second, true, "");
        assert_eq!(e.pending_answers(), before);
        assert!(replies.try_recv().is_err());
        assert_eq!(e.log.back().unwrap()["donation"], "Donatty");
        assert_eq!(e.log.back().unwrap()["status"], "played");
    }

    #[test]
    fn order_reuses_only_an_exact_upcoming_cover_before_announcement() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let mut e = app.inner.lock();
        let pid = e.lib.active.clone();
        let url = "https://example.test/one";
        let art = "https://example.test/one.jpg";
        e.lib.add(&pid, vec![json!({"url":url,"thumbnail":art})]);
        for (page, expected) in [("https://example.test/two", ""), (url, art)] {
            let item = e.entry(Origin::Test, Value::Null, "Test".into());
            e.queue_validated(item, page, json!({"url":page,"title":"Same title"}), None);
            assert_eq!(string(&e.added, "thumbnail"), expected);
            assert_eq!(
                string(&e.orders.back().unwrap().meta, "thumbnail"),
                expected
            );
        }
    }

    #[test]
    fn reuse_requires_matching_rules_route_and_fresh_track() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let mut e = app.inner.lock();
        let url = "https://youtu.be/abcdef12345";
        let first = e.check_for(url.into());
        assert!(Arc::ptr_eq(&first, &e.check_for(url.into())));
        e.s["music_min_likes"] = json!(1);
        assert!(!Arc::ptr_eq(&first, &e.check_for(url.into())));
        drop(first);
        let meta = json!({"url":url,"duration":20.,"like_count":2,"repeatable":true});
        let item = e.entry(Origin::Order("old".into()), meta.clone(), "a".into());
        let stream = |age| {
            Arc::new(Track {
                initial: None,
                secondary: None,
                checked: Instant::now() - age,
                meta: meta.clone(),
                site: "youtube.com".into(),
                audio: music::Stream {
                    url: "https://cdn.test/track".into(),
                    headers: String::new(),
                },
                video: None,
                proxy: String::new(),
            })
        };
        assert!(item.ready.set(Ok(stream(Duration::ZERO))).is_ok());
        e.orders.push_back(item);
        assert!(e.repeat(url, url).is_some());
        assert!(e.repeat("https://youtu.be/abcdef12346", url).is_none());
        e.s["music_proxy"] = json!("http://127.0.0.1:5000");
        assert!(e.repeat(url, url).is_none());
        e.s["music_proxy"] = json!("");
        e.s["music_min_likes"] = json!(3);
        assert!(e.repeat(url, url).is_none());
        e.s["music_min_likes"] = json!(1);
        e.orders[0].ready = Ready::default();
        assert!(
            e.orders[0]
                .ready
                .set(Ok(stream(STREAM_TTL + Duration::from_secs(1))))
                .is_ok()
        );
        assert!(e.repeat(url, url).is_none());
    }
}
