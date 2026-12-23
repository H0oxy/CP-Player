//! Prepare plans, not five pairs of open decoders. Each task follows one
//! ordered edge of the current personal queue until either end changes.
use super::*;
use crate::{
    audio::crossfade::{CueHints, PreparedPair, Reference, render_preview},
    media::{CacheFile, Cached},
};
use std::sync::Weak;
use tokio::sync::Semaphore;

#[derive(PartialEq, Clone)]
struct Pair {
    keys: [String; 2],
    intro: f64,
    outro: f64,
    reference: Option<Reference>,
    normalize: bool,
}

impl Pair {
    fn new(a: &Value, b: &Value, hints: CueHints, normalize: bool) -> Self {
        let mark = |x: f64| if (0.15..=24.).contains(&x) { x } else { 0. };
        Self {
            keys: [a, b].map(|r| url_key(string(r, "url"))),
            intro: mark(hints.intro),
            outro: mark(hints.outro),
            reference: hints.reference,
            normalize,
        }
    }

    fn gains(&self, cache: &Cache) -> Option<[f64; 2]> {
        if self.normalize {
            Some([cache.gain(&self.keys[0])?, cache.gain(&self.keys[1])?])
        } else {
            Some([0.; 2])
        }
    }
}

struct Ready {
    files: [Weak<CacheFile>; 2],
    gains: [f64; 2],
    prepared: Arc<PreparedPair>,
}

impl Ready {
    fn valid(&self, key: &Pair, cache: &Cache) -> bool {
        key.gains(cache) == Some(self.gains)
            && key.keys.iter().zip(&self.files).all(|(k, f)| {
                cache
                    .file(k)
                    .is_some_and(|c| Arc::as_ptr(&c.path) == f.as_ptr())
            })
    }
}

struct Job {
    key: Pair,
    result: Arc<OnceLock<Ready>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) struct Pairs {
    jobs: Vec<Job>,
    lane: Arc<Semaphore>,
}

impl Default for Pairs {
    fn default() -> Self {
        Self {
            jobs: Vec::new(),
            lane: Arc::new(Semaphore::new(1)),
        }
    }
}

impl Pairs {
    pub(super) fn clear(&mut self) {
        self.jobs.clear();
    }
}

impl Engine {
    pub(crate) fn prepared_mix(
        &self,
        a: &Value,
        b: &Value,
        hints: CueHints,
    ) -> Option<Arc<PreparedPair>> {
        let jobs = &self.endings.1.jobs;
        if jobs.is_empty() {
            return None;
        }
        let key = Pair::new(a, b, hints, self.s["normalize"] == true);
        let ready = jobs.iter().find(|job| job.key == key)?.result.get()?;
        ready
            .valid(&key, &self.cache)
            .then(|| ready.prepared.clone())
    }

    pub(super) fn prepare_pairs(&mut self, next: &[Entry]) {
        if self.paused || self.s["crossfade_seconds"].as_u64().unwrap_or_default() == 0 {
            self.endings.1.clear();
            return;
        }
        let mut previous = std::mem::take(&mut self.endings.1.jobs);
        let Some(current) = self.current.as_ref() else {
            return;
        };
        let normalize = self.s["normalize"] == true;
        for (from, b) in std::iter::once(current).chain(next).zip(next) {
            if [from, b]
                .iter()
                .any(|e| e.is_request() || e.audio_key() != e.key())
                || b.resume_at != 0.
                || b.heard != 0.
                || from.audio_key() == b.audio_key()
            {
                continue;
            }
            let hints = CueHints {
                intro: b.meta["mix_intro"].as_f64().unwrap_or_default(),
                outro: if std::ptr::eq(from, current) {
                    self.current_outro()
                } else {
                    from.meta["mix_outro"].as_f64().unwrap_or_default()
                },
                reference: Reference::pair(&from.meta, &b.meta),
                ..Default::default()
            };
            let key = Pair::new(&from.meta, &b.meta, hints, normalize);
            let queue = &mut self.endings.1;
            if queue.jobs.iter().any(|j| j.key == key) {
                continue;
            }
            if let Some(i) = previous.iter().position(|j| {
                j.key == key && j.result.get().is_none_or(|r| r.valid(&key, &self.cache))
            }) {
                queue.jobs.push(previous.swap_remove(i));
                continue;
            }
            let result = Arc::new(OnceLock::new());
            let task = tokio::spawn(prepare_pair(
                self.cache.clone(),
                queue.lane.clone(),
                key.clone(),
                result.clone(),
            ));
            queue.jobs.push(Job { key, result, task });
        }
    }
}

async fn read(file: Cached, gain: f64, outgoing: bool) -> Option<(Vec<u8>, f64)> {
    let source = Source {
        track: file.track,
        local: Some(file.path),
        gain,
        expected: file.seconds,
    };
    let mut window = AutoSource::window(source, outgoing, None).await?;
    Some((window.pcm.take_head(), window.source.expected))
}

async fn prepare_pair(
    cache: Arc<Cache>,
    lane: Arc<Semaphore>,
    key: Pair,
    result: Arc<OnceLock<Ready>>,
) {
    // Drop each file handle immediately. A missing neighbor must not pin
    // audio, reserve a decoder or block the next eligible pair.
    let cache = cache.as_ref();
    let wait = |k| async move {
        drop(cache.wait_for_file(k).await);
        if key.normalize {
            cache.wait_for_gain(k).await;
        }
    };
    tokio::join!(wait(&key.keys[0]), wait(&key.keys[1]));
    // Debounce edits and give the loudness pass and initial playback priority.
    sleep(Duration::from_millis(1100)).await;
    let lane = lane.acquire_owned().await.unwrap();
    let decode = async {
        let _slot = cache.analysis_slot().await;
        let gains = key.gains(cache)?;
        let a = cache.file(&key.keys[0])?;
        let b = cache.file(&key.keys[1])?;
        let files = [Arc::downgrade(&a.path), Arc::downgrade(&b.path)];
        let left = read(a, gains[0], true).await?;
        let right = read(b, gains[1], false).await?;
        Some((left, right, files, gains))
    };
    let Ok(Some(((tail, duration), (head, span), files, gains))) =
        tokio::time::timeout(Duration::from_secs(30), decode).await
    else {
        return;
    };
    let hints = CueHints {
        intro: key.intro,
        outro: key.outro,
        incoming_seconds: span,
        reference: key.reference,
    };
    // An in-flight blocking render cannot be aborted. Keep the one-worker
    // permit with it, and publish only to this job's private result cell.
    let _ = tokio::task::spawn_blocking(move || {
        let _lane = lane;
        if let Some(plan) = render_preview(&tail, &head, duration, hints, [None, None])
            && let Some(prepared) = PreparedPair::new(plan, &tail, &head)
        {
            let _ = result.set(Ready {
                files,
                gains,
                prepared: Arc::new(prepared),
            });
        }
    })
    .await;
}

#[cfg(test)]
mod tests;
