//! Short-lived hints for sizing the outgoing buffer. Only the verified
//! stereo decoder output can authorize a cut at the actual handoff.
use super::*;
use std::sync::OnceLock;

mod pairs;

struct Scan {
    seconds: Arc<OnceLock<f64>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
pub(in crate::engine) struct Endings(HashMap<String, Scan>, pairs::Pairs);

impl Endings {
    pub(in crate::engine) fn clear(&mut self) {
        self.0.clear();
        self.1.clear();
    }

    pub(in crate::engine) fn seconds(&self, key: &str) -> f64 {
        self.0
            .get(key)
            .and_then(|s| s.seconds.get())
            .copied()
            .unwrap_or_default()
    }
}

impl Engine {
    pub(in crate::engine) fn prepare_endings(&mut self, next: &[Entry]) {
        let enabled = self.s["crossfade_seconds"].as_u64().unwrap_or_default() > 0
            || self.switch_fade_ms() > 0;
        if !enabled || self.current.is_none() {
            self.endings.clear();
            return;
        }
        let mut previous = std::mem::take(&mut self.endings.0);
        for item in self.current.iter().chain(next).filter(|e| !e.is_request()) {
            let key = item.audio_key();
            if self.endings.0.contains_key(&key) {
                continue;
            }
            let scan = previous.remove(&key).unwrap_or_else(|| {
                let seconds = Arc::new(OnceLock::new());
                let result = seconds.clone();
                let cache = self.cache.clone();
                let changed = self.changed.clone();
                let key = key.clone();
                let task = tokio::spawn(async move {
                    // Never resolve or download a song just to look for silence.
                    let copy = cache.wait_for_file(&key).await;
                    let source = Source {
                        local: Some(copy.path),
                        track: copy.track,
                        expected: copy.seconds,
                        gain: 0.,
                    };
                    let seek = (copy.seconds - 48.).max(0.);
                    let read = source.analysis_window(&cache, seek, 48);
                    if let Ok(Ok(bytes)) = tokio::time::timeout(Duration::from_secs(30), read).await
                    {
                        let quiet = crate::audio::crossfade::estimate_ending(&bytes);
                        let _ = result.set(quiet);
                        if quiet > 0. {
                            changed.notify_one();
                        }
                    }
                });
                Scan { seconds, task }
            });
            self.endings.0.insert(key, scan);
        }
        self.reserve_mix();
        self.prepare_pairs(next);
    }
}

#[tokio::test]
async fn ending_hints_follow_the_queue_and_exclude_requests() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    let tracks = (0..7)
        .map(|i| json!({"url":format!("https://example.test/{i}")}))
        .collect();
    e.lib.add(&pid, tracks);
    e.take_next();
    let mut next = e.lookahead();
    assert_eq!(next.len(), 5);
    e.prepare_endings(&next);
    assert_eq!(e.endings.0.len(), 6);
    let last = next[4].audio_key();
    let second = next[1].audio_key();
    e.endings.0[&second].seconds.set(8.6).unwrap();
    next.swap(0, 1);
    next[4].origin = Origin::Test;
    e.prepare_endings(&next);
    assert_eq!(e.endings.seconds(&second), 8.6);
    assert!(!e.endings.0.contains_key(&last));
    e.prepare_endings(&[]);
    assert_eq!(e.endings.0.len(), 1);
    e.s["switch_fade_ms"] = json!(0);
    e.s["crossfade_seconds"] = json!(0);
    e.prepare_endings(&next);
    assert!(e.endings.0.is_empty());
}
