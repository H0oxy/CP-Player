//! Separate reservation, parallel catalogue work and ordered queue insertion.
use super::*;
use music::timing;

const VALIDATION_BUDGET: Duration = Duration::from_secs(25);
const METADATA_TTL: Duration = Duration::from_secs(300);
pub type Validation = Result<(Value, Option<Arc<Track>>)>;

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
            + self.orders.len()
            + usize::from(
                self.current
                    .as_ref()
                    .is_some_and(|e| matches!(e.origin, Origin::Order(_))),
            )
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

    pub fn received(&mut self, oid: &str, user: &str, text: &str) {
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
        item.received = Some(start);
        if self.traces.len() >= 256 {
            self.traces.pop_front();
        }
        self.traces.push_back((item.id, start));
        timing(item.trace(), "received");
        self.event(&item, "received");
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
                    self.notice("Twitch уже отметил заказ выполненным. Вернуть баллы нельзя");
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
                self.record("refund", &item, "Заказ отменён в Twitch");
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
        self.notice(format!("Заказ от {} не принят: {reason}", item.user));
    }

    pub fn commit_order(&mut self, oid: String, _user: String, text: String, result: Validation) {
        // Cancellation, logout or a duplicate result can win the race.
        if !self.checking.contains_key(&oid) {
            return;
        }
        let checked = result.and_then(|(meta, track)| {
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
        let mut item = self.checking.remove(&oid).unwrap();
        item.meta = meta;
        if let Some(t) = track
            && t.proxy == string(&self.s, "music_proxy")
        {
            let _ = item.ready.set(Ok(t));
        }
        timing(item.trace(), "queued");
        self.event(&item, "accepted");
        self.orders.push_back(item);
        self.wake();
    }

    fn repeat(&self, text: &str) -> Option<(Value, Option<Arc<Track>>)> {
        let query = music::query(text, &self.s).ok()?;
        if query.starts_with("ytsearch") {
            return None;
        }
        let key = url_key(&query);
        let cached = self.cache.file(&key)?;
        let track = cached.track;
        if track.meta["repeatable"] != true
            || track.checked.elapsed() > METADATA_TTL
            || url_key(string(&track.meta, "url")) != key
            || !cached.path.is_file()
        {
            return None;
        }
        let mut meta = track.meta.clone();
        // Keep the catalogue duration if it is more restrictive.
        let duration = meta["duration"]
            .as_f64()
            .unwrap_or_default()
            .max(cached.seconds);
        meta["duration"] = json!(duration);
        music::recheck(text, &meta, &self.s).ok()?;
        Some((meta, Some(track)))
    }
}

pub async fn validate(inner: Shared, oid: String, text: String) -> Validation {
    let (settings, imminent, trace) = {
        let e = inner.lock();
        let trace = e.checking.get(&oid).context("Заказ отменён")?.trace();
        timing(trace, "validation_start");
        if let Some(repeat) = e.repeat(&text) {
            timing(trace, "cache_hit");
            timing(trace, "validation_end");
            return Ok(repeat);
        }
        (e.s.clone(), !e.paused && e.orders.len() < LOOKAHEAD, trace)
    };
    let lookup = music::URGENT.scope(trace, music::vet(&text, &settings, imminent));
    let result = tokio::time::timeout(VALIDATION_BUDGET, lookup).await;
    timing(trace, "validation_end");
    let (meta, track) = result.context("Время проверки заказа истекло (25 с)")??;
    Ok((meta, track.map(Arc::new)))
}

#[cfg(test)]
pub async fn order(inner: Shared, oid: String, user: String, text: String) {
    inner.lock().received(&oid, &user, &text);
    let result = validate(inner.clone(), oid.clone(), text.clone()).await;
    inner.lock().commit_order(oid, user, text, result);
}
