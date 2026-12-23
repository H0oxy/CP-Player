//! Cancellable analysis and reversible ordering of a personal playlist.
mod analysis;
mod native;
mod parallel;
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
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Weak,
};
use tokio::{task::AbortHandle, time::timeout};

const SCAN_BUDGET: Duration = Duration::from_secs(40);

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
    // Recover completed enabled mixes from their saved original slots.
    // Never persist a failed lookup as a measurement.
    completed: HashMap<String, u64>,
}

impl Job {
    pub(super) fn restore(&mut self, lib: &Library, settings: &Value) {
        for list in &lib.lists {
            let Some(rows) = list.completed_mix_rows() else {
                continue;
            };
            // Older versions saved the permutation, but no scan marker.
            if rows
                .iter()
                .filter(|row| Profile::stored(row).is_some_and(Profile::useful))
                .nth(1)
                .is_some()
            {
                self.completed
                    .insert(list.id.clone(), scan_key(rows, settings));
            }
        }
    }

    fn estimate(&mut self, start: Instant, now: Instant, samples: usize) {
        let left = self.total - self.processed;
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

// Measurements refer to exact source slots. A metadata lookup may replace
// the backing vector without changing which recordings occupy those slots.
fn same_order(current: &[Value], source: &[Value]) -> bool {
    std::ptr::eq(current, source)
        || current.len() == source.len()
            && current
                .iter()
                .zip(source)
                .all(|(a, b)| a["url"] == b["url"])
}

// Applying and restoring an order both replace the original Arc. Ignore
// cosmetic metadata, but retry missing rows after an edit or route change.
fn scan_key<'a>(rows: impl IntoIterator<Item = &'a Value>, settings: &Value) -> u64 {
    let mut hash = DefaultHasher::new();
    settings["music_sites"].hash(&mut hash);
    settings["music_proxy"].hash(&mut hash);
    for row in rows {
        string(row, "url").hash(&mut hash);
        (duration(row).round() as u32).hash(&mut hash);
    }
    hash.finish()
}

fn saved_profiles(db: &Profiles, rows: &[Value]) -> Vec<Profile> {
    rows.iter()
        .map(|row| {
            db.get(&url_key(string(row, "url")), duration(row))
                .or_else(|| Profile::stored(row))
                .unwrap_or_default()
        })
        .collect()
}

struct SavedMix {
    ordered: (Vec<Value>, Vec<usize>),
    profiles: Vec<Profile>,
}

async fn saved_mix(
    db: Arc<Profiles>,
    source: &Arc<Vec<Value>>,
    slots: Option<Arc<Vec<usize>>>,
) -> Option<SavedMix> {
    let rows = source.clone();
    tokio::task::spawn_blocking(move || {
        let profiles = saved_profiles(&db, &rows);
        let ordered =
            analysis::arrange_from_slots(&rows, &profiles, slots.as_deref().map(Vec::as_slice))?;
        Some(SavedMix { ordered, profiles })
    })
    .await
    .ok()?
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
            let (source, db, slots) = {
                let mut e = inner.lock();
                if e.lib.save_error().is_some() {
                    return;
                }
                if !e.lib.get(&pid).is_some_and(|p| p.needs_mix_refresh())
                    || e.enable_reference_mix(&pid) > 0
                {
                    continue;
                }
                let list = e.lib.get(&pid).unwrap();
                (
                    list.tracks.clone(),
                    e.profiles.clone(),
                    list.original_slots(),
                )
            };
            let Some(mix) = saved_mix(db, &source, slots).await else {
                continue;
            };
            let mut e = inner.lock();
            if e.lib.save_error().is_none()
                && e.lib
                    .get(&pid)
                    .is_some_and(|p| p.needs_mix_refresh() && same_order(&p.tracks, &source))
            {
                e.publish_mix(&pid, &source, mix.ordered, &mix.profiles);
            }
        }
    }

    // Callers validate the sequence under this same engine lock.
    // Only re-annotate rows updated while the worker was sorting.
    fn publish_mix(
        &mut self,
        pid: &str,
        source: &Arc<Vec<Value>>,
        (mut tracks, order): (Vec<Value>, Vec<usize>),
        profiles: &[Profile],
    ) {
        let list = self.lib.get(pid).unwrap();
        let current = &list.tracks;
        if !Arc::ptr_eq(current, source) {
            for (row, &i) in tracks.iter_mut().zip(&order) {
                if current[i] != source[i] {
                    *row = profiles[i].annotate(current[i].clone());
                }
            }
        }
        let playing = self.playing_in(pid).to_owned();
        // Sorting available profiles while another list owns the scanner
        // must not mark unvisited rows as scanned across a restart.
        let pending = !list.smart_mix()
            && profiles.iter().any(|p| !p.valid())
            && self.harmonic.completed.get(pid) != Some(&scan_key(current.iter(), &self.s));
        self.lib.apply_mix(pid, tracks, order, &playing, pending);
        self.wake();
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

    // A reference mix is already ordered. Re-enabling it must not shuffle
    // the pairs or compete with the background analyzer.
    pub(crate) fn enable_reference_mix(&mut self, pid: &str) -> usize {
        let Some(list) = self.lib.get(pid) else {
            return 0;
        };
        let count = list
            .tracks
            .windows(2)
            .filter(|rows| crate::audio::crossfade::Reference::pair(&rows[0], &rows[1]).is_some())
            .count();
        // An ordering upgrade must preserve the exported pairs too.
        // Applying the identity order updates only the version and
        // composes with the saved permutation used to turn the mix off.
        if count > 0 && (!list.smart_mix() || list.needs_mix_refresh()) {
            let playing = self.playing_in(pid).to_owned();
            let tracks = (*list.tracks).clone();
            let order = (0..tracks.len()).collect();
            self.lib.apply_mix(pid, tracks, order, &playing, true);
            self.wake();
        }
        count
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

    fn publish_saved_mix(
        &mut self,
        pid: &str,
        source: &Arc<Vec<Value>>,
        mix: SavedMix,
    ) -> Result<(), Value> {
        if let Some(reason) = self.lib.save_error() {
            return Err(json!({"error":reason}));
        }
        if self.harmonic.task.is_some() && self.harmonic.pid == pid
            || self
                .lib
                .get(pid)
                .is_none_or(|p| p.smart_mix() || !same_order(&p.tracks, source))
        {
            return Err(
                json!({"error":crate::i18n::text("Плейлист изменился", "The playlist changed")}),
            );
        }
        self.publish_mix(pid, source, mix.ordered, &mix.profiles);
        Ok(())
    }

    // While another playlist owns the scanner, an already measured list
    // can still be sorted locally. The command awaits its own result so
    // polls, cancellation and progress continue to belong to the scanner.
    pub async fn harmonic_enable(inner: &Shared, pid: &str) -> Value {
        let (source, db) = {
            let mut e = inner.lock();
            if e.lib.save_error().is_none() && e.enable_reference_mix(pid) > 0 {
                return json!({"state":"done","pid":pid,"result_pid":pid});
            }
            if e.harmonic.task.is_none() || e.harmonic.pid == pid {
                return e.harmonic_start(inner.clone(), pid);
            }
            let Some(list) = e
                .lib
                .get(pid)
                .filter(|p| !p.smart_mix() && p.tracks.len() >= 2)
            else {
                return json!({"error":crate::i18n::text("Плейлист изменился", "The playlist changed")});
            };
            (list.tracks.clone(), e.profiles.clone())
        };
        let Some(mix) = saved_mix(db, &source, None).await else {
            return json!({"error":crate::i18n::text(
                "Не хватает замеров. Дождитесь окончания анализа другого плейлиста.",
                "Not enough measurements. Wait for the other playlist to finish."
            )});
        };
        if let Err(error) = inner.lock().publish_saved_mix(pid, &source, mix) {
            return error;
        }
        Library::flush_pending(inner).await;
        if let Some(reason) = inner.lock().lib.save_error() {
            return json!({"error":reason});
        }
        json!({"state":"done","pid":pid,"result_pid":pid})
    }

    fn harmonic_start(&mut self, inner: Shared, pid: &str) -> Value {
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
        let same = self.harmonic.source.ptr_eq(&Arc::downgrade(&source))
            && self.harmonic.measurements.len() == source.len();
        let mut completed = std::mem::take(&mut self.harmonic.completed);
        if completed.len() > self.lib.lists.len() {
            completed.retain(|pid, _| self.lib.get(pid).is_some());
        }
        let key = scan_key(source.iter(), &self.s);
        let repeat = completed.get(pid) == Some(&key);
        let id = self.harmonic.id + 1;
        let mut job = Job {
            id,
            state: "running",
            pid: pid.into(),
            total: source.len(),
            source: Arc::downgrade(&source),
            completed,
            measurements: if repeat {
                Arc::default()
            } else if same {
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
        if repeat {
            job.processed = job.total;
        } else {
            for (index, profile) in job.measurements.iter().enumerate() {
                if profile.valid() {
                    job.processed += 1;
                    job.analyzed += usize::from(profile.useful());
                } else {
                    pending.push(index);
                }
            }
        }
        let task = tokio::spawn(analyze(
            Arc::downgrade(&inner),
            id,
            source,
            pending,
            repeat,
            key,
        ));
        job.task = Some(task.abort_handle());
        self.harmonic = job;
        self.harmonic_status()
    }

    fn harmonic_current(&mut self, id: u64, source: &Arc<Vec<Value>>) -> bool {
        let job = &mut self.harmonic;
        if job.id != id || job.state != "running" {
            return false;
        }
        if let Some(list) = self.lib.get(&job.pid) {
            let current = Arc::downgrade(&list.tracks);
            if job.source.ptr_eq(&current) {
                return true;
            }
            if same_order(&list.tracks, source) {
                // Compare URLs only once per changed snapshot, not per scan.
                job.source = current;
                return true;
            }
        }
        job.fail(crate::i18n::text(
            "Плейлист изменился. Запустите анализ заново.",
            "The playlist changed. Restart the analysis.",
        ));
        false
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
    repeat: bool,
    key: u64,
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
    let mut limit = parallel::Limit::new(*crate::media::ANALYSIS_SLOTS);
    let mut scans = stream::FuturesUnordered::new();
    let mut pending = pending.into_iter();
    loop {
        {
            let Some(inner) = owner.upgrade() else { return };
            let mut e = inner.lock();
            if !e.harmonic_current(id, &tracks) {
                return;
            }
            // A smaller limit drains existing work without cancelling a
            // download or issuing its requests a second time.
            let free = limit.available(&e).saturating_sub(scans.len());
            for index in pending.by_ref().take(free) {
                let cache = e.cache.clone();
                let settings =
                    json!({"music_sites":e.s["music_sites"],"music_proxy":e.s["music_proxy"]});
                let track = &tracks[index];
                let db = &db;
                let pool = &pool;
                scans.push(async move {
                    let key = url_key(string(track, "url"));
                    let seconds = duration(track);
                    if let Some(profile) = db.get(&key, seconds) {
                        return (index, profile, None);
                    }
                    let start = Instant::now();
                    let measured = timeout(SCAN_BUDGET, scan(&cache, pool, track, &settings))
                        .await
                        .ok()
                        .flatten();
                    let profile = measured.unwrap_or_default();
                    if profile.outro.is_some() {
                        db.insert(&key, seconds, profile);
                    }
                    (index, profile, Some((start.elapsed(), measured.is_some())))
                });
            }
        }
        let Some((index, profile, sample)) = scans.next().await else {
            break;
        };
        if let Some((elapsed, success)) = sample {
            limit.completed(elapsed, success);
        }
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
        // Account for the actual overlapping first batch, including this row.
        let samples = (job.processed - cached).max(scans.len() + 1);
        job.estimate(started, Instant::now(), samples);
    }
    if !repeat {
        db.flush(true).await;
    }
    let (data, source) = {
        let Some(inner) = owner.upgrade() else { return };
        let mut e = inner.lock();
        if !e.harmonic_current(id, &tracks) {
            return;
        }
        (
            e.harmonic.measurements.clone(),
            e.lib.get(&e.harmonic.pid).unwrap().tracks.clone(),
        )
    };
    let list = source.clone();
    let db = db.clone();
    let ordered = tokio::task::spawn_blocking(move || {
        // Full playback may have improved partial profiles since the last
        // mix. Read them again, including rows previously left unmeasured.
        let data = if repeat {
            Arc::new(saved_profiles(&db, &list))
        } else {
            data
        };
        arrange(&list, &data).map(|result| (result, data))
    })
    .await;
    let Some(inner) = owner.upgrade() else {
        return;
    };
    {
        let mut e = inner.lock();
        if !e.harmonic_current(id, &tracks) {
            return;
        }
        let Ok(Some((ordered, profiles))) = ordered else {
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
        // Only remember the original inputs. Routes and durations may have
        // changed during the scan without invalidating the URL order.
        e.harmonic.completed.insert(pid.clone(), key);
        if repeat {
            e.harmonic.analyzed = profiles.iter().filter(|p| p.useful()).count();
            e.harmonic.measurements = profiles.clone();
        }
        e.publish_mix(&pid, &source, ordered, &profiles);
        e.harmonic.result_pid = pid;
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
                native::analyze_local(cached.path.open().ok()?, cached.seconds)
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
            None => {
                // Queue extra work before the provider's shorter lookup
                // timeout. This wait still counts toward SCAN_BUDGET.
                static LOOKUPS: tokio::sync::Semaphore =
                    tokio::sync::Semaphore::const_new(music::MAX_PREFETCH);
                let _lookup = LOOKUPS.acquire().await.ok()?;
                music::analysis_track(page, proxy).await.ok()?
            }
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
    let slot = cache.analysis_slot().await;
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        measure(&head, tail.as_deref(), short)
    })
    .await
    .ok()
}
