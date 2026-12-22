//! Music actually delivered during an OBS broadcast. This ledger never
//! participates in Twitch decisions. Store the original track page only.
use super::*;
use serde::{Deserialize, Serialize};
mod report;
mod storage;
#[cfg(test)]
mod tests;

const FILE: &str = "airtime.json";
const LIVE: &str = "airtime.live.json";
const KEEP: usize = 8;
const KEEP_TRACKS: usize = 4096;
const CHECKPOINT: u64 = 30;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Serialize, Deserialize)]
struct Play {
    time: u64,
    user: String,
    kind: String,
    title: String,
    artist: String,
    thumbnail: String,
    url: String,
    duration: f64,
    seconds: f64,
    // An entry ID is unique only within this player lifetime.
    #[serde(skip)]
    eid: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Session {
    id: String,
    ticket: u64,
    started: u64,
    last_seen: u64,
    ended: Option<u64>,
    tracks: Vec<Arc<Play>>,
}

#[derive(Default)]
pub(super) struct Airtime {
    sessions: VecDeque<Session>,
    // None = missing or stale Bridge, Some(0) = confirmed offline.
    ticket: Option<u64>,
    clock: f64,
    row: Option<usize>,
    pub(super) rev: u64,
    checkpoint: u64,
    dirty: bool,
    archive: bool,
    blocked: bool,
    error: Option<String>,
    retry: Option<Instant>,
}

impl Airtime {
    fn trim(&mut self) {
        self.sessions.truncate(KEEP);
        // Keep the entire current broadcast even after a marathon.
        let mut total = 0;
        for (i, s) in self.sessions.iter().enumerate() {
            total += s.tracks.len();
            if i > 0 && total > KEEP_TRACKS {
                self.sessions.truncate(i);
                break;
            }
        }
    }

    fn changed(&mut self, time: u64) {
        self.rev += 1;
        self.dirty = true;
        self.checkpoint = time;
    }

    fn live(&self) -> bool {
        self.ticket.is_some_and(|t| t != 0)
    }

    fn observe(&mut self, ticket: Option<u64>, time: u64, baseline: f64) {
        self.ticket = ticket;
        self.rev += 1;
        self.clock = baseline;
        self.row = None;
        if let Some(last) = self.sessions.front_mut()
            && last.ended.is_none()
        {
            // A missing heartbeat pauses collection. Only the same continuous
            // OBS broadcast may resume, including after a player restart.
            if ticket.is_none() {
                self.changed(time);
                return;
            }
            if ticket == Some(last.ticket) {
                return;
            }
            last.ended = Some(last.last_seen);
            self.archive = true;
            self.changed(time);
        }
        if let Some(ticket) = ticket.filter(|t| *t != 0) {
            self.archive = true;
            self.sessions.push_front(Session {
                id: format!("{:016x}", rand::random::<u64>()),
                ticket,
                started: time,
                last_seen: time,
                ended: None,
                tracks: Vec::new(),
            });
            self.trim();
            self.changed(time);
        }
    }

    fn sample(&mut self, item: Option<&Entry>, elapsed: f64, time: u64) {
        if !self.live() {
            return;
        }
        let Some(session) = self.sessions.front_mut() else {
            return;
        };
        session.last_seen = time;
        let delta = elapsed - self.clock;
        self.clock = elapsed;
        let Some(item) = item.filter(|e| delta > 0. && !e.url().is_empty()) else {
            return;
        };
        let tracks = &mut session.tracks;
        let row = self
            .row
            .filter(|&i| tracks[i].eid == item.id)
            .or_else(|| tracks.iter().rposition(|p| p.eid == item.id));
        let new_play = row.is_none();
        let index = row.unwrap_or_else(|| {
            let test = matches!(item.origin, Origin::Donation(Donation { test: true, .. }));
            tracks.push(Arc::new(Play {
                eid: item.id,
                time,
                user: item.user.clone(),
                kind: if test { "test" } else { item.kind() }.into(),
                title: string(&item.meta, "title").into(),
                artist: string(&item.meta, "artist").into(),
                thumbnail: string(&item.meta, "thumbnail").into(),
                url: item.url().into(),
                duration: item.duration(),
                seconds: 0.,
            }));
            tracks.len() - 1
        });
        self.row = Some(index);
        Arc::make_mut(&mut tracks[index]).seconds += delta;
        if new_play {
            self.trim();
        }
        if new_play || time.saturating_sub(self.checkpoint) >= CHECKPOINT {
            self.changed(time);
        }
    }
}

impl Engine {
    pub(crate) fn observe_broadcast(&mut self, ticket: Option<u64>) {
        let ledger = &mut self.airtime;
        let before = ledger.rev;
        if ledger.ticket != ticket {
            ledger.observe(ticket, now(), self.playback.audible_seconds());
        }
        if ledger.live() {
            ledger.sample(
                self.current.as_ref(),
                self.playback.audible_seconds(),
                now(),
            );
        }
        if ledger.rev != before {
            self.events.state_changed();
        }
    }

    // Consume the final block before swapping the playback clock. A seek or
    // output retry keeps the original entry, so it only extends its first row.
    pub(super) fn close_airtime_segment(&mut self) {
        let ledger = &mut self.airtime;
        if ledger.live() && self.current.is_some() {
            let time = now();
            ledger.sample(self.current.as_ref(), self.playback.audible_seconds(), time);
            if ledger.clock > 0. {
                ledger.changed(time);
            }
            ledger.clock = 0.;
        }
    }
}
