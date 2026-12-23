//! A bounded index of numeric measurements, shared by playback and every playlist.
use super::Profile;
use crate::store;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use parking_lot::Mutex;
use ring::digest::{SHA256, digest};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use tokio::sync::Semaphore;

const LIMIT: usize = 10_000;
// Include both detailed edges when estimating the largest compact index.
const MAX_INDEX_BYTES: u64 = 1280 * LIMIT as u64;
const FILE: &str = "mix-profiles-v1.json";
type Rows = HashMap<String, (u32, Profile)>;

#[derive(Default)]
struct State {
    rows: Rows,
    dirty: bool,
    last_write: Option<Instant>,
}

pub(crate) struct Profiles {
    path: PathBuf,
    data: Mutex<State>,
    writer: Arc<tokio::sync::Mutex<()>>,
    learning: Arc<Semaphore>,
}

// Keys can contain private share tokens. Never persist URLs or audio.
fn id(key: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest(&SHA256, key.as_bytes()))
}

impl Profiles {
    pub(crate) fn load(dir: &Path) -> Arc<Self> {
        let path = dir.join(FILE);
        let mut rows: Rows = path
            .metadata()
            .ok()
            .filter(|m| m.len() <= MAX_INDEX_BYTES)
            .and_then(|_| std::fs::read(&path).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if rows.len() > LIMIT {
            rows.clear();
        }
        rows.retain(|key, (_, p)| key.len() == 43 && p.valid_values());
        Arc::new(Self {
            path,
            data: Mutex::new(State {
                rows,
                ..Default::default()
            }),
            writer: Default::default(),
            learning: Arc::new(Semaphore::new(1)),
        })
    }

    pub(super) fn get(&self, key: &str, duration: f64) -> Option<Profile> {
        let id = id(key);
        let (seconds, profile) = *self.data.lock().rows.get(&id)?;
        (seconds == 0 || duration <= 0. || (duration - seconds as f64).abs() <= 1.)
            .then_some(profile)
    }

    pub(super) fn insert(&self, key: &str, duration: f64, profile: Profile) {
        if !profile.valid() || key.is_empty() {
            return;
        }
        let id = id(key);
        let mut state = self.data.lock();
        let row = (duration.round() as u32, profile);
        if state.rows.get(&id) == Some(&row) {
            return;
        }
        if state.rows.len() >= LIMIT && !state.rows.contains_key(&id) {
            // Evict a small batch to amortize pruning without tracking listening history.
            let remove: Vec<_> = state.rows.keys().take(250).cloned().collect();
            for key in remove {
                state.rows.remove(&key);
            }
        }
        state.rows.insert(id, row);
        state.dirty = true;
    }

    // Serialize writes outside both the audio callbacks and the engine lock.
    // The blocking task owns the writer permit even if its caller is cancelled.
    pub(crate) async fn flush(self: &Arc<Self>, force: bool) {
        let writer = if force {
            self.writer.clone().lock_owned().await
        } else if let Ok(guard) = self.writer.clone().try_lock_owned() {
            guard
        } else {
            return;
        };
        {
            let state = self.data.lock();
            if !state.dirty
                || (!force && state.last_write.is_some_and(|t| t.elapsed().as_secs() < 15))
            {
                return;
            }
        }
        let db = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _writer = writer;
            let rows = {
                let mut s = db.data.lock();
                s.dirty = false;
                s.last_write = Some(Instant::now());
                s.rows.clone()
            };
            if store::write_compact_json(&db.path, &rows).is_err() {
                db.data.lock().dirty = true;
            }
        })
        .await;
    }

    pub(crate) async fn shutdown(self: &Arc<Self>) {
        let _guard = self.learning.acquire().await;
        self.flush(true).await;
    }

    pub(in crate::engine) fn capture(
        &self,
        key: &str,
        seconds: f64,
    ) -> Option<super::samples::Capture> {
        // A stream can acquire a verified duration only at EOF. Keep the
        // bounded windows until then and validate them in learn().
        (seconds <= 0.
            || !self
                .get(key, seconds)
                .is_some_and(|p| p.playback_ready(seconds)))
        .then(super::samples::Capture::new)
    }

    pub(in crate::engine) fn learn(
        self: &Arc<Self>,
        key: String,
        seconds: f64,
        pcm: super::samples::Capture,
    ) {
        if !pcm.complete(seconds)
            || self
                .get(&key, seconds)
                .is_some_and(|p| p.playback_ready(seconds))
        {
            return;
        }
        let Ok(permit) = self.learning.clone().try_acquire_owned() else {
            return;
        };
        let db = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut profile = pcm.profile(seconds);
            if !profile.detailed()
                && let Some(old) = db.get(&key, seconds)
            {
                if profile.tail.is_none() {
                    return;
                }
                // A quiet opening can leave only the ending measurable.
                profile.head = profile.head.or(old.head);
                profile.intro = profile.intro.or(old.intro);
                profile.bpm = profile.bpm.or(old.bpm);
                profile.key = profile.key.or(old.key);
            }
            db.insert(&key, seconds, profile);
        });
    }
}
