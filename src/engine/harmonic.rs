//! Cancellable analysis and reversible ordering of a personal playlist.
mod analysis;
mod native;
mod profiles;
mod ranges;
mod samples;
mod segments;
pub(crate) use profiles::Profiles;
pub(super) use samples::Capture;
#[cfg(test)]
mod tests;

use super::*;
use analysis::{Profile, arrange, measure};
use futures_util::{StreamExt, stream};
use std::sync::Weak;
use tokio::{task::AbortHandle, time::timeout};

// Pipeline catalogue lookups, decoding and measurement. The media cache
// separately limits FFmpeg, and urgent playback retains a lookup slot.
const IN_FLIGHT: usize = 5;

#[derive(Default)]
pub(super) struct Job {
    id: u64,
    pid: String,
    state: &'static str,
    total: usize,
    processed: usize,
    analyzed: usize,
    estimated_end: Option<Instant>,
    result_pid: String,
    error: Option<&'static str>,
    task: Option<AbortHandle>,
    // Also keep incomplete measurements until the next playlist job.
    source: Weak<Vec<Value>>,
    measurements: Arc<Vec<Profile>>,
}

impl Job {
    fn estimate(&mut self, start: Instant, now: Instant, completed: usize) {
        let left = self.total - self.processed;
        // The first completions overlap. Avoid charging the entire startup
        // delay to each song while the first batch is still in flight.
        let samples = completed.max(IN_FLIGHT.min(left + completed));
        if left > 0 && samples > 0 {
            let seconds = (now - start).as_secs_f64() * left as f64 / samples as f64;
            self.estimated_end = now.checked_add(Duration::from_secs_f64(seconds));
        }
    }

    fn remaining(&self, now: Instant) -> Option<u64> {
        if self.state != "running" || self.processed >= self.total {
            return None;
        }
        let left = self.estimated_end?.checked_duration_since(now)?;
        Some(left.as_secs_f64().ceil() as u64)
    }

    fn fail(&mut self, message: &'static str) {
        self.state = "error";
        self.error = Some(message);
        self.task = None;
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Engine {
    // Once per ranking change, one playlist at a time. Never start a
    // decoder or a catalogue request as a side effect of opening Luma.
    pub(crate) async fn refresh_smart_mixes(inner: Shared) {
        let pending: Vec<_> = inner
            .lock()
            .lib
            .lists
            .iter()
            .filter(|list| list.needs_mix_refresh())
            .map(|list| list.id.clone())
            .collect();
        for pid in pending {
            let (source, db) = {
                let e = inner.lock();
                if e.lib.save_error().is_some() {
                    return;
                }
                let Some(list) = e.lib.get(&pid).filter(|p| p.needs_mix_refresh()) else {
                    continue;
                };
                (list.tracks.clone(), e.profiles.clone())
            };
            let snapshot = source.clone();
            let result = tokio::task::spawn_blocking(move || {
                let profiles: Vec<_> = snapshot
                    .iter()
                    .map(|row| {
                        db.get(&url_key(string(row, "url")), duration(row))
                            .or_else(|| Profile::stored(row))
                            .unwrap_or_default()
                    })
                    .collect();
                arrange(&snapshot, &profiles)
            })
            .await;
            let Ok(Some((tracks, order))) = result else {
                continue;
            };
            let mut e = inner.lock();
            if e.lib.save_error().is_none()
                && e.lib
                    .get(&pid)
                    .is_some_and(|p| p.needs_mix_refresh() && Arc::ptr_eq(&p.tracks, &source))
            {
                let playing = e.playing_in(&pid).to_owned();
                e.lib.apply_mix(&pid, tracks, order, &playing);
                e.wake();
            }
        }
    }

    pub fn harmonic_status(&self) -> Value {
        let j = &self.harmonic;
        // A failed library replacement leaves the mix in memory. Report
        // the failure until the standard Save again action succeeds.
        let error = if j.state == "done" {
            self.lib.save_error()
        } else {
            j.error
        };
        let state = if error.is_some() {
            "error"
        } else if j.id == 0
            || (j.state == "done" && !self.lib.get(&j.result_pid).is_some_and(|p| p.smart_mix()))
        {
            "idle"
        } else {
            j.state
        };
        let mut status = json!({
            "job": j.id, "pid":j.pid, "state":state,
            "eta_seconds":j.remaining(Instant::now()),
            "total":j.total,"processed":j.processed,"analyzed":j.analyzed,"result_pid":j.result_pid
        });
        if let Some(reason) = error {
            status["error"] = json!(reason);
        }
        status
    }

    pub fn harmonic_cancel(&mut self, id: u64) -> Value {
        // After publication only the explicit off command restores the list.
        if id == self.harmonic.id && self.harmonic.result_pid.is_empty() {
            self.stop_harmonic();
        }
        self.harmonic_status()
    }

    pub fn stop_harmonic(&mut self) {
        if let Some(task) = self.harmonic.task.take() {
            self.harmonic.state = "cancelled";
            task.abort();
        }
    }

    fn playing_in(&self, pid: &str) -> &str {
        self.current
            .as_ref()
            .filter(|item| matches!(&item.origin, Origin::Playlist(id) if id == pid))
            .map(Entry::url)
            .unwrap_or_default()
    }

    pub fn harmonic_off(&mut self, pid: &str) -> Value {
        if !self.lib.get(pid).is_some_and(|p| p.smart_mix()) {
            return json!({});
        }
        let playing = self.playing_in(pid).to_owned();
        self.lib.restore_order(pid, &playing);
        self.wake();
        json!({})
    }

    pub fn harmonic_start(&mut self, inner: Shared, pid: &str) -> Value {
        if self.harmonic.task.is_some() {
            return json!({"error":crate::i18n::text(
                "Уже анализирую плейлист. Дождитесь окончания или отмените анализ.",
                "A playlist is being analyzed. Wait for it to finish or cancel it first."
            )});
        }
        let Some(list) = self.lib.get(pid).filter(|p| p.tracks.len() >= 2) else {
            return json!({"error":crate::i18n::text("В плейлисте нужно хотя бы два трека", "The playlist needs at least two tracks")});
        };
        if let Some(error) = self.lib.save_error() {
            return json!({"error":error});
        }
        if list.smart_mix() {
            return json!({"error":crate::i18n::text("Умный микс уже включён", "Smart mix is already on")});
        }
        let source = list.tracks.clone();
        let same = self.harmonic.source.ptr_eq(&Arc::downgrade(&source));
        let id = self.harmonic.id + 1;
        let mut job = Job {
            id,
            state: "running",
            pid: pid.into(),
            total: source.len(),
            source: Arc::downgrade(&source),
            measurements: if same {
                self.harmonic.measurements.clone()
            } else {
                Arc::new(vec![Profile::default(); source.len()])
            },
            estimated_end: None,
            processed: 0,
            analyzed: 0,
            result_pid: String::new(),
            error: None,
            task: None,
        };
        let mut pending = Vec::new();
        for (index, profile) in job.measurements.iter().enumerate() {
            if profile.valid() {
                job.processed += 1;
                job.analyzed += usize::from(profile.useful());
            } else {
                pending.push(index);
            }
        }
        let task = tokio::spawn(analyze(Arc::downgrade(&inner), id, source, pending));
        job.task = Some(task.abort_handle());
        self.harmonic = job;
        self.harmonic_status()
    }

    fn harmonic_current(&mut self, id: u64, source: &Arc<Vec<Value>>) -> bool {
        let job = &mut self.harmonic;
        if job.id != id || job.state != "running" {
            return false;
        }
        if !self
            .lib
            .get(&job.pid)
            .is_some_and(|p| Arc::ptr_eq(&p.tracks, source))
        {
            job.fail(crate::i18n::text(
                "Плейлист изменился. Запустите анализ заново.",
                "The playlist changed. Restart the analysis.",
            ));
            return false;
        }
        true
    }
}

// Index only requested URLs. The queue and the library remain usable while
// the worker scans shared snapshots, including mixes from older versions.
fn reuse(
    lists: Vec<Arc<Vec<Value>>>,
    tracks: &[Value],
    pending: &[usize],
) -> Vec<(usize, Profile)> {
    let mut needed: HashMap<_, _> = pending
        .iter()
        .filter_map(|&i| {
            let url = string(&tracks[i], "url");
            (!url.is_empty()).then(|| (url_key(url), i))
        })
        .collect();
    let mut found = Vec::new();
    for row in lists.iter().rev().flat_map(|list| list.iter()) {
        if needed.is_empty() {
            break;
        }
        if let Some(profile) = Profile::stored(row)
            && let std::collections::hash_map::Entry::Occupied(slot) =
                needed.entry(url_key(string(row, "url")))
        {
            let i = *slot.get();
            let old = row["duration"].as_f64().unwrap_or_default();
            let new = tracks[i]["duration"].as_f64().unwrap_or_default();
            if old <= 0. || new <= 0. || (old - new).abs() <= 1. {
                slot.remove();
                found.push((i, profile));
            }
        }
    }
    found
}

async fn analyze(
    owner: Weak<parking_lot::Mutex<Engine>>,
    id: u64,
    tracks: Arc<Vec<Value>>,
    mut pending: Vec<usize>,
) {
    let Some(db) = owner.upgrade().map(|inner| inner.lock().profiles.clone()) else {
        return;
    };
    if !pending.is_empty() {
        let lists = {
            let Some(inner) = owner.upgrade() else {
                return;
            };
            let e = inner.lock();
            e.lib.lists.iter().map(|list| list.tracks.clone()).collect()
        };
        let source = tracks.clone();
        let indices = pending.clone();
        let store = db.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let mut found = Vec::new();
            let mut missing = Vec::new();
            for i in indices {
                let row = &source[i];
                if let Some(profile) = store.get(&url_key(string(row, "url")), duration(row)) {
                    found.push((i, profile));
                } else {
                    missing.push(i);
                }
            }
            if !missing.is_empty() {
                for (i, profile) in reuse(lists, &source, &missing) {
                    store.insert(
                        &url_key(string(&source[i], "url")),
                        duration(&source[i]),
                        profile,
                    );
                    found.push((i, profile));
                }
            }
            found
        })
        .await
        .unwrap_or_default();
        if !saved.is_empty() {
            let Some(inner) = owner.upgrade() else {
                return;
            };
            let mut e = inner.lock();
            if !e.harmonic_current(id, &tracks) {
                return;
            }
            let job = &mut e.harmonic;
            let profiles = Arc::make_mut(&mut job.measurements);
            for (index, profile) in saved {
                profiles[index] = profile;
                job.processed += 1;
                job.analyzed += usize::from(profile.useful());
            }
            pending.retain(|&i| !profiles[i].valid());
        }
    }
    let started = Instant::now();
    let cached = tracks.len() - pending.len();
    let pool = ranges::Pool::default();
    let scans = stream::iter(pending)
        .map(|index| {
            let inputs = owner.upgrade().and_then(|inner| {
                let mut e = inner.lock();
                if !e.harmonic_current(id, &tracks) {
                    return None;
                }
                let settings =
                    json!({"music_sites":e.s["music_sites"],"music_proxy":e.s["music_proxy"]});
                Some((e.cache.clone(), settings))
            });
            let track = &tracks[index];
            let db = &db;
            let pool = &pool;
            async move {
                let (cache, settings) = inputs?;
                let key = url_key(string(track, "url"));
                let seconds = duration(track);
                if let Some(profile) = db.get(&key, seconds) {
                    return Some((index, profile));
                }
                let profile = timeout(
                    Duration::from_secs(40),
                    scan(&cache, pool, track, &settings),
                )
                .await
                .ok()
                .flatten()
                .unwrap_or_default();
                if profile.outro.is_some() {
                    db.insert(&key, seconds, profile);
                }
                Some((index, profile))
            }
        })
        .buffer_unordered(IN_FLIGHT);
    tokio::pin!(scans);
    while let Some(result) = scans.next().await {
        let Some((index, profile)) = result else {
            return;
        };
        let Some(inner) = owner.upgrade() else { return };
        let mut e = inner.lock();
        if !e.harmonic_current(id, &tracks) {
            return;
        }
        let job = &mut e.harmonic;
        // Save by source index, never by completion order. Cancelled jobs
        // retain successful measurements for a restart of the same snapshot.
        Arc::make_mut(&mut job.measurements)[index] = profile;
        job.processed += 1;
        job.analyzed += usize::from(profile.useful());
        job.estimate(started, Instant::now(), job.processed - cached);
    }
    db.flush(true).await;
    let data = {
        let Some(inner) = owner.upgrade() else { return };
        let mut e = inner.lock();
        if !e.harmonic_current(id, &tracks) {
            return;
        }
        e.harmonic.measurements.clone()
    };
    let list = tracks.clone();
    let ordered = tokio::task::spawn_blocking(move || arrange(&list, &data)).await;
    let Some(inner) = owner.upgrade() else {
        return;
    };
    {
        let mut e = inner.lock();
        if !e.harmonic_current(id, &tracks) {
            return;
        }
        let Ok(Some((tracks, order))) = ordered else {
            e.harmonic.fail(crate::i18n::text(
                "Для сортировки нужно распознать параметры хотя бы двух треков.",
                "Sorting requires measurements for at least two tracks.",
            ));
            return;
        };
        if e.lib.save_error().is_some() {
            e.harmonic.fail(crate::i18n::text(
                "Не удалось сохранить плейлист. Проверьте доступ к файлу.",
                "Could not save the playlist. Check file access.",
            ));
            return;
        }
        let pid = e.harmonic.pid.clone();
        let playing = e.playing_in(&pid).to_owned();
        e.lib.apply_mix(&pid, tracks, order, &playing);
        e.harmonic.result_pid = pid;
        e.wake();
    }
    loop {
        Library::flush_pending(&inner).await;
        {
            let mut e = inner.lock();
            if e.harmonic.id != id || e.harmonic.state != "running" {
                return;
            }
            if !e.lib.write_pending() {
                e.harmonic.task = None;
                e.harmonic.state = "done";
                e.events.state_changed();
                return;
            }
        }
        // A concurrent position change superseded the snapshot.
        sleep(Duration::from_millis(100)).await;
    }
}

fn duration(row: &Value) -> f64 {
    row["duration"].as_f64().unwrap_or_default()
}

async fn remote_profile(
    cache: &Cache,
    pool: &ranges::Pool,
    audio: &music::Stream,
    proxy: &str,
    seconds: f64,
    size: Option<u64>,
    wav: bool,
) -> Option<Profile> {
    let slot = cache.analysis_slot().await;
    let mut input = pool
        .fetch(&audio.url, &audio.headers, proxy, seconds, size, wav)
        .await?;
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let seconds = segments::compact(&mut input, seconds).unwrap_or(seconds);
        native::analyze(input, seconds)
    })
    .await
    .ok()?
}

async fn scan(
    cache: &Cache,
    pool: &ranges::Pool,
    meta: &Value,
    settings: &Value,
) -> Option<Profile> {
    let page = string(meta, "url");
    let mut first = None;
    let source = if let Some(file) = cache.file(&url_key(page)) {
        {
            let slot = cache.analysis_slot().await;
            let cached = file.clone();
            if let Ok(Some(profile)) = tokio::task::spawn_blocking(move || {
                let _slot = slot;
                native::analyze(cached.path.open().ok()?, cached.seconds)
            })
            .await
            {
                return Some(profile);
            }
        }
        Source {
            local: Some(file.path),
            track: file.track,
            expected: file.seconds,
            gain: 0.,
        }
    } else {
        music::allow(page, settings).ok()?;
        let proxy = string(settings, "music_proxy");
        let direct = if let Some(format) = music::direct::format(page) {
            let stream = music::Stream {
                url: page.to_owned(),
                headers: String::new(),
            };
            if format != "aiff"
                && let Some(profile) = remote_profile(
                    cache,
                    pool,
                    &stream,
                    proxy,
                    duration(meta),
                    None,
                    format == "wav",
                )
                .await
            {
                return Some(profile);
            }
            let _slot = cache.analysis_slot().await;
            music::direct::sample(page, proxy, format).await
        } else {
            None
        };
        let track = match direct {
            Some((track, head)) => {
                first = Some(head);
                track
            }
            None => music::analysis_track(page, proxy).await.ok()?,
        };
        let expected = track.meta["duration"]
            .as_f64()
            .filter(|n| *n > 0.)
            .or_else(|| meta["duration"].as_f64())
            .unwrap_or_default();
        if first.is_none()
            && track.meta["analysis_http"] == true
            && let Some(profile) = remote_profile(
                cache,
                pool,
                &track.audio,
                proxy,
                expected,
                track.meta["analysis_size"].as_u64(),
                false,
            )
            .await
        {
            return Some(profile);
        }
        Source {
            local: None,
            track: Arc::new(track),
            expected,
            gain: 0.,
        }
    };
    let duration = source.expected;
    let short = duration > 0. && duration <= 48.;
    let (head, tail) = tokio::join!(
        async {
            match first {
                Some(head) => Some(head),
                None => source
                    .analysis_window(cache, 0., if short { 48 } else { 24 })
                    .await
                    .ok(),
            }
        },
        async {
            if duration > 48. {
                source.analysis_window(cache, duration - 24., 24).await.ok()
            } else {
                None
            }
        }
    );
    let head = head?;
    tokio::task::spawn_blocking(move || measure(&head, tail.as_deref(), short))
        .await
        .ok()
}
