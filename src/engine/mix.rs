//! Session-only recommendations. One lookup in flight, no saved playlist,
//! and no decoder or history retained by this queue filler.
use super::*;

#[derive(Default)]
pub(super) struct Mix {
    epoch: u64,
    seeds: VecDeque<String>,
    seen: HashSet<String>,
    ids: HashSet<u64>,
    title: String,
    retry: Option<Instant>,
    wake: Arc<Notify>,
    cancel: Arc<Notify>,
}

impl Mix {
    pub(super) fn notify(&self) {
        if !self.seeds.is_empty() {
            self.wake.notify_one();
        }
    }
    pub(super) fn state(&self) -> Value {
        if self.seeds.is_empty() {
            return Value::Null;
        }
        json!({"title":self.title,"retry":self.retry.is_some(),"epoch":self.epoch})
    }
}

impl Engine {
    pub fn mix_epoch(&self) -> u64 {
        self.mix.epoch
    }
    pub fn stop_mix(&mut self) {
        self.mix.cancel.notify_one();
        let ids = std::mem::take(&mut self.mix.ids);
        self.orders.retain(|e| !ids.contains(&e.id));
        self.mix = Mix {
            epoch: self.mix.epoch + 1,
            wake: self.mix.wake.clone(),
            ..Mix::default()
        };
        self.mix.wake.notify_one();
        self.wake();
    }

    pub fn start_mix(&mut self, page: String, title: String, tracks: Vec<Value>) -> Value {
        self.stop_mix();
        self.mix.seen.insert(url_key(&page));
        self.mix.seeds.push_back(page);
        self.mix.title = title;
        let n = self.fill_mix(tracks);
        self.mix.wake.notify_one();
        json!({"added":n})
    }

    fn fill_mix(&mut self, tracks: Vec<Value>) -> usize {
        let mut skip = self.queued_keys();
        skip.extend(self.previous.iter().map(Entry::key));
        let mut n = 0;
        for track in tracks {
            if n == 20 || self.manual_full() {
                break;
            }
            let url = string(&track, "url").to_owned();
            let key = url_key(&url);
            if skip.contains(&key)
                || self.mix.seen.contains(&key)
                || music::jam::seed(&url, &self.s).is_err()
                || store::banned(&self.s, &track).is_some()
            {
                continue;
            }
            if self.enqueue_manual(track)["error"].is_null() {
                self.mix.ids.insert(self.orders.back().unwrap().id);
                self.mix.seeds.push_back(url);
                if self.mix.seeds.len() > 25 {
                    self.mix.seeds.pop_front();
                }
                self.mix.seen.insert(key);
                n += 1;
            }
        }
        // Keep a bounded history for sessions lasting days.
        if self.mix.seen.len() > 2048 {
            self.mix.seen = skip;
        }
        n
    }

    fn next_seed(&mut self) -> Option<(u64, String, String)> {
        if self.mix.seeds.is_empty()
            || self.orders.len() - self.personal_start() > 5
            || self.paused
            || self.mix.retry.is_some_and(|t| t > Instant::now())
        {
            return None;
        }
        self.mix
            .ids
            .retain(|id| self.current.iter().chain(&self.orders).any(|e| e.id == *id));
        let next = self.mix.seeds.pop_back()?;
        self.mix.seeds.push_front(next.clone());
        Some((
            self.mix.epoch,
            next,
            string(&self.s, "music_proxy").to_owned(),
        ))
    }
}

pub(super) async fn run(inner: Shared) {
    let wake = inner.lock().mix.wake.clone();
    loop {
        let (job, cancel) = {
            let mut e = inner.lock();
            (e.next_seed(), e.mix.cancel.clone())
        };
        let Some((epoch, page, proxy)) = job else {
            let retry = inner.lock().mix.retry;
            tokio::select! {
                _=wake.notified()=>{},
                _=sleep(retry.map_or(Duration::ZERO,|t|t.saturating_duration_since(Instant::now()))), if retry.is_some_and(|t|t>Instant::now()) =>{},
            }
            continue;
        };
        let allow = music::jam::seed(&page, &inner.lock().s).is_ok();
        let result = if allow {
            tokio::select! {
                _=cancel.notified()=>continue,
                result=tokio::time::timeout(Duration::from_secs(32), music::jam::related(&page,&proxy))=>result.ok().and_then(Result::ok)
            }
        } else {
            None
        };
        let mut e = inner.lock();
        if e.mix.epoch != epoch || string(&e.s, "music_proxy") != proxy {
            continue;
        }
        let n = e.fill_mix(result.unwrap_or_default());
        e.mix.retry = (n == 0).then(|| Instant::now() + Duration::from_secs(45));
        e.events.state_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refill_keeps_the_playing_recommendation_owned_by_the_mix() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let mut e = app.inner.lock();
        let song = |i: usize| json!({"url":format!("https://www.youtube.com/watch?v={i:011}"),"title":format!("song {i}")});
        e.start_mix(
            string(&song(0), "url").into(),
            "seed".into(),
            (1..=6).map(song).collect(),
        );
        e.take_next();
        assert!(e.next_seed().is_some());
        let manual = e.manual_entry(song(40)).unwrap();
        e.play_selected(manual);
        e.stop_mix();
        assert!(e.orders.is_empty());
        assert_eq!(e.current.as_ref().unwrap().meta, song(40));
    }
    #[test]
    fn only_own_generated_tracks_are_replenished_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let mut e = app.inner.lock();
        let song = |i: usize| json!({"url":format!("https://www.youtube.com/watch?v={i:011}"),"title":format!("song {i}")});
        e.enqueue_manual(song(1));
        e.s["blacklist"] = json!([song(2)["url"]]);
        let started = e.start_mix(
            string(&song(0), "url").into(),
            "song 0".into(),
            (0..50).map(song).collect(),
        );
        assert_eq!(started["added"], 20);
        assert!(e.next_seed().is_none());
        e.orders.truncate(5);
        assert!(e.next_seed().is_some());
        assert_eq!(e.fill_mix((0..50).map(song).collect()), 20);
        let request = e.entry(Origin::Test, song(77), "viewer".into());
        e.orders.push_front(request);
        e.stop_mix();
        assert_eq!(e.orders.len(), 2);
        assert!(e.orders[0].is_request());
        assert_eq!(e.orders[1].meta["title"], "song 1");
        assert!(e.next_seed().is_none());
    }
}
