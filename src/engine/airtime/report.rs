//! Dock-only summaries and playlist export. The widget gets no session data.
use super::*;

fn leader<'a>(names: impl Iterator<Item = &'a str>) -> (&'a str, usize) {
    let mut counts = HashMap::new();
    let mut best = ("", 0);
    for name in names.map(str::trim).filter(|s| !s.is_empty()) {
        let n = counts.entry(name).or_insert(0);
        *n += 1;
        if *n > best.1 {
            best = (name, *n);
        }
    }
    best
}

impl Play {
    fn metadata(&self) -> Value {
        json!({"title":self.title,"artist":self.artist,"url":self.url,
            "thumbnail":self.thumbnail,"duration":self.duration})
    }
}

impl Session {
    fn playlist_id(&self) -> String {
        format!("live-{}", self.id)
    }

    fn summary(&self, lib: &Library, live: bool) -> Value {
        let requests = self
            .tracks
            .iter()
            .filter(|t| matches!(t.kind.as_str(), "order" | "donation"));
        let (top_user, user_count) = leader(requests.clone().map(|t| t.user.as_str()));
        let (artist, artist_count) = leader(self.tracks.iter().map(|t| t.artist.as_str()));
        let donations = requests.clone().filter(|t| t.kind == "donation").count();
        let mut songs = HashMap::new();
        let mut seconds = 0.;
        for (index, t) in self.tracks.iter().enumerate() {
            seconds += t.seconds;
            let v = songs
                .entry(url_key(&t.url))
                .or_insert((index, 0usize, 0f64));
            v.1 += 1;
            v.2 += t.seconds;
        }
        let mut songs: Vec<_> = songs.into_values().collect();
        let by_popularity = |a: &(usize, usize, f64), b: &(usize, usize, f64)| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.total_cmp(&a.2))
                .then_with(|| a.0.cmp(&b.0))
        };
        if songs.len() > 5 {
            songs.select_nth_unstable_by(5, by_popularity);
            songs.truncate(5);
        }
        songs.sort_unstable_by(by_popularity);
        let top_tracks: Vec<_> = songs
            .into_iter()
            .map(|(i, count, seconds)| {
                let item = &self.tracks[i];
                json!({"title":item.title,"artist":item.artist,"count":count,"seconds":seconds})
            })
            .collect();
        let playlist = lib.get(&self.playlist_id());
        let ended = self.ended.or_else(|| (!live).then_some(self.last_seen));
        json!({
            "id":self.id,"started":self.started,"ended":ended,"seconds":seconds,
            "count":self.tracks.len(),"requests":requests.count(),"donations":donations,
            "artist":artist,"artist_count":artist_count,"top_user":top_user,"user_count":user_count,
            "playlist_id":playlist.map(|p|&p.id),"top_tracks":top_tracks,
        })
    }

    fn metadata(&self) -> Vec<Value> {
        let mut seen = HashSet::new();
        self.tracks
            .iter()
            .filter(|t| !t.url.is_empty() && seen.insert(url_key(&t.url)))
            .map(|t| t.metadata())
            .collect()
    }
}

fn missing() -> Value {
    json!({"error":crate::i18n::text("Эфир не найден. Обновите историю","Broadcast not found. Refresh history.")})
}

impl Engine {
    // Plays are appended in order. Retention removes entire sessions, never individual rows.
    pub(in crate::engine) fn airtime_track(&self, id: &str, index: usize) -> Option<Value> {
        let session = self.airtime.sessions.iter().find(|s| s.id == id)?;
        Some(session.tracks.get(index)?.metadata())
    }

    pub fn has_broadcast(&self, id: &str) -> bool {
        self.airtime.sessions.iter().any(|session| session.id == id)
    }

    pub fn airtime_history(&self) -> Value {
        let a = &self.airtime;
        let sessions: Vec<_> = a
            .sessions
            .iter()
            .map(|s| s.summary(&self.lib, a.live()))
            .collect();
        json!({"instance":self.instance,"streaming":a.ticket.map(|id|id!=0),"rev":a.rev,"error":a.error,"sessions":sessions})
    }

    pub fn airtime_tracks(&self, id: &str) -> Value {
        match self.airtime.sessions.iter().find(|s| s.id == id) {
            Some(session) => {
                json!({"instance":self.instance, "id":session.id,"tracks":session.tracks})
            }
            None => missing(),
        }
    }

    pub fn save_airtime(&mut self, id: &str, name: &str) -> Value {
        let Some(session) = self.airtime.sessions.iter().find(|s| s.id == id) else {
            return missing();
        };
        if let Some(message) = self.lib.save_error()
            && !self.lib.can_retry()
        {
            return json!({"error":message});
        }
        let tracks = session.metadata();
        if tracks.is_empty() {
            return json!({"error":crate::i18n::text("В этом эфире ещё не звучала музыка","No music has played in this broadcast yet.")});
        }
        let name = match name.trim() {
            "" => crate::i18n::text("Музыка эфира", "Stream playlist"),
            name => name,
        };
        let pid = session.playlist_id();
        let added = self.lib.save_broadcast(&pid, name, tracks);
        if added == 0 && self.lib.can_retry() {
            self.lib.retry_save();
        }
        if let Some(error) = self.lib.save_error() {
            return json!({"error":error});
        }
        self.events.state_changed();
        json!({"id":pid,"added":added})
    }
}
