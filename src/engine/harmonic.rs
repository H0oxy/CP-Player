//! Explicit, cancellable analysis of a personal playlist. The source,
//! playback cursor and viewer queue never move.
mod analysis;
#[cfg(test)]
mod tests;

use super::*;
use analysis::{Mode, Profile, arrange, measure};
use std::sync::Weak;
use tokio::{task::AbortHandle, time::timeout};

#[derive(Default)]
pub(super) struct Job {
    id: u64,
    pid: String,
    state: &'static str,
    total: usize,
    processed: usize,
    analyzed: usize,
    result_pid: String,
    error: Option<&'static str>,
    task: Option<AbortHandle>,
    // At most the last playlist's measurements. Avoid repeat downloads
    // when the user asks for a different order of the same snapshot.
    source: Weak<Vec<Value>>,
    measurements: Arc<Vec<Profile>>,
}

impl Job {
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
    pub fn harmonic_status(&self) -> Value {
        let j = &self.harmonic;
        // A failed library replacement leaves the copy in memory. Report
        // the failure until the standard Save again action succeeds.
        let error = if j.state == "done" {
            self.lib.save_error()
        } else {
            j.error
        };
        let state = if error.is_some() {
            "error"
        } else if j.id == 0 || (j.state == "done" && self.lib.get(&j.result_pid).is_none()) {
            "idle"
        } else {
            j.state
        };
        let mut status = json!({
            "job": j.id, "pid":j.pid, "state":state,
            "total":j.total,"processed":j.processed,"analyzed":j.analyzed,"result_pid":j.result_pid
        });
        if let Some(reason) = error {
            status["error"] = json!(reason);
        }
        status
    }

    pub fn harmonic_cancel(&mut self, id: u64) -> Value {
        // Once the copy is in the library it belongs to the user. It may
        // already be open or edited while its initial write is completing.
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

    pub fn harmonic_start(&mut self, inner: Shared, pid: &str, mode: &str) -> Value {
        if self.harmonic.task.is_some() {
            return json!({"error":crate::i18n::text(
                "Уже анализирую плейлист. Дождитесь окончания или отмените анализ.",
                "A playlist is being analyzed. Wait for it to finish or cancel it first."
            )});
        }
        let Some(mode) = Mode::parse(mode) else {
            return json!({"error":crate::i18n::text("Неизвестный режим сортировки", "Unknown sorting mode")});
        };
        let Some(list) = self.lib.get(pid).filter(|p| p.tracks.len() >= 2) else {
            return json!({"error":crate::i18n::text("В плейлисте нужно хотя бы два трека", "The playlist needs at least two tracks")});
        };
        if let Some(error) = self.lib.save_error() {
            return json!({"error":error});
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
            processed: 0,
            analyzed: 0,
            result_pid: String::new(),
            error: None,
            task: None,
            measurements: if same {
                self.harmonic.measurements.clone()
            } else {
                Arc::default()
            },
        };
        let previous = job.measurements.clone();
        let task = tokio::spawn(analyze(Arc::downgrade(&inner), id, mode, source, previous));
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

async fn analyze(
    owner: Weak<parking_lot::Mutex<Engine>>,
    id: u64,
    mode: Mode,
    tracks: Arc<Vec<Value>>,
    previous: Arc<Vec<Profile>>,
) {
    let mut measurements = Vec::with_capacity(tracks.len());
    for (index, track) in tracks.iter().enumerate() {
        let (cache, settings) = {
            let Some(inner) = owner.upgrade() else { return };
            let mut e = inner.lock();
            if !e.harmonic_current(id, &tracks) {
                return;
            }
            (
                e.cache.clone(),
                json!({"music_sites":e.s["music_sites"],"music_proxy":e.s["music_proxy"]}),
            )
        };
        let profile = match previous.get(index).filter(|p| p.valid()) {
            Some(profile) => *profile,
            None => timeout(Duration::from_secs(40), scan(&cache, track, &settings))
                .await
                .ok()
                .flatten()
                .unwrap_or_default(),
        };
        measurements.push(profile);
        {
            let Some(inner) = owner.upgrade() else {
                return;
            };
            let mut e = inner.lock();
            if !e.harmonic_current(id, &tracks) {
                return;
            }
            e.harmonic.processed += 1;
            e.harmonic.analyzed += usize::from(profile.useful(mode));
        }
        tokio::task::yield_now().await;
    }
    let profiles = Arc::new(measurements);
    let list = tracks.clone();
    let data = profiles.clone();
    let ordered = tokio::task::spawn_blocking(move || arrange(&list, &data, mode)).await;
    let Some(inner) = owner.upgrade() else {
        return;
    };
    {
        let mut e = inner.lock();
        if !e.harmonic_current(id, &tracks) {
            return;
        }
        e.harmonic.measurements = profiles;
        let Ok(Some(tracks)) = ordered else {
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
        let list = e.lib.get(&e.harmonic.pid).unwrap();
        let name = format!("{} · {}", mode.label(), list.name);
        e.harmonic.result_pid = e.lib.save_mix(&name, tracks);
        e.events.state_changed();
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

async fn scan(cache: &Cache, meta: &Value, settings: &Value) -> Option<Profile> {
    let page = string(meta, "url");
    let source = if let Some(file) = cache.file(&url_key(page)) {
        Source {
            local: Some(file.path),
            track: file.track,
            expected: file.seconds,
            gain: 0.,
        }
    } else {
        music::allow(page, settings).ok()?;
        let direct = {
            let _slot = cache.analysis_slot().await;
            music::direct::playlist(page, settings).await
        };
        let mut track = match direct {
            Some(track) => track,
            None => music::resolve(page, string(settings, "music_proxy"))
                .await
                .ok()?,
        };
        // Analysis never takes over a probe decoder or promotes a background lookup.
        track.initial = None;
        let expected = track.meta["duration"]
            .as_f64()
            .filter(|n| *n > 0.)
            .or_else(|| meta["duration"].as_f64())
            .unwrap_or_default();
        Source {
            local: None,
            track: Arc::new(track),
            expected,
            gain: 0.,
        }
    };
    let duration = source.expected;
    let short = duration > 0. && duration <= 48.;
    let head = source
        .analysis_window(cache, 0., if short { 48 } else { 24 })
        .await
        .ok()?;
    let tail = if duration > 48. {
        source.analysis_window(cache, duration - 24., 24).await.ok()
    } else {
        None
    };
    tokio::task::spawn_blocking(move || measure(&head, tail.as_deref(), short))
        .await
        .ok()
}
