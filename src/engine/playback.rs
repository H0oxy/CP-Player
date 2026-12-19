use super::*;
use music::timing;

pub(super) struct Start {
    pcm: crate::media::Prepared,
    track: Arc<Track>,
    key: String,
    local: bool,
    expected: f64,
    gain: f64,
    seek: f64,
}

fn policy(item: &Entry, track: &Track, settings: &Value) -> Result<bool, Failure> {
    let alternate = track.site == "soundcloud.com"
        && (music::fallback::youtube(item.url()) || item.meta["from_youtube"] == true);
    if alternate {
        music::fallback::recheck(track, settings, matches!(item.origin, Origin::Order(_)))
            .map_err(|e| Failure::Rejected(e.to_string()))?;
    }
    for meta in [&item.meta, &track.meta] {
        if let Some(reason) = store::banned(settings, meta) {
            return Err(Failure::Rejected(reason));
        }
    }
    Ok(alternate)
}

async fn prepare(
    inner: &Shared,
    item: &Entry,
    requested: f64,
    last_try: bool,
) -> Result<Start, Failure> {
    let (cache, settings) = {
        let e = inner.lock();
        (e.cache.clone(), e.s.clone())
    };
    let cached = cache.file(&item.audio_key());
    let track = if let Some(c) = &cached {
        let _ = item.ready.set(Ok(c.track.clone()));
        c.track.clone()
    } else {
        let mode = if requested > 0. || item.heard > 0. {
            Lookup::Recover
        } else if last_try {
            Lookup::Alternate
        } else {
            Lookup::Start
        };
        let result = music::URGENT
            .scope(item.trace(), item.resolve(&settings, mode))
            .await;
        result.map_err(Failure::Stream)?
    };
    policy(item, &track, &settings)?;
    let key = item.audio_key();
    let cached = cached.or_else(|| cache.file(&key));
    let local = cached.is_some();
    let expected = cached.as_ref().map(|c| c.seconds).unwrap_or_else(|| {
        track.meta["duration"]
            .as_f64()
            .filter(|d| *d > 0.)
            .unwrap_or(item.duration())
    });
    let seek = cached
        .as_ref()
        .map_or(requested, |c| requested.min((c.seconds - 0.5).max(0.)));
    let gain = item.gain.unwrap_or_else(|| {
        if settings["normalize"] == true {
            cache.gain(&key)
        } else {
            0.
        }
    });
    let source = Source {
        track: track.clone(),
        local: cached.map(|c| c.path),
        gain,
        expected,
    };
    let pcm = cache.prepare(&source, seek).await.map_err(|err| {
        if local && seek == 0. {
            cache.invalidate(&key);
        }
        Failure::Stream(err)
    })?;
    timing(item.trace(), "first_pcm");
    Ok(Start {
        pcm,
        track,
        key,
        local,
        expected,
        gain,
        seek,
    })
}

pub(super) async fn prepare_head(inner: &Shared, generation: u64, id: u64) {
    for number in 0..=RETRIES {
        if number > 0 {
            sleep(Duration::from_millis(if number == 1 { 350 } else { 1200 })).await;
        }
        let (mut item, proxy) = {
            let e = inner.lock();
            let Some(head) = e
                .immediate()
                .filter(|o| o.id == id && e.generation == generation)
            else {
                return;
            };
            (head.clone(), e.proxy.clone())
        };
        if number > 0 {
            item.ready = Ready::default();
        }
        let result = prepare(inner, &item, item.resume_at, number == RETRIES).await;
        let mut e = inner.lock();
        if e.generation != generation
            || e.immediate().is_none_or(|o| o.id != id)
            || proxy != string(&e.s, "music_proxy")
        {
            return;
        }
        let result = result.and_then(|start| {
            policy(&item, &start.track, &e.s)?;
            Ok(start)
        });
        let reason = match result {
            Ok(start) => {
                e.play_now(id);
                e.current.as_mut().unwrap().ready = item.ready;
                e.prepared = Some(start);
                return;
            }
            Err(Failure::Stream(err)) if number < RETRIES && !err.is::<music::Unavailable>() => {
                continue;
            }
            Err(Failure::Stream(err)) => err.to_string(),
            Err(Failure::StreamDevice(reason) | Failure::Rejected(reason)) => reason,
        };
        let rejected = e.orders.pop_front().unwrap();
        e.answer(&rejected, false, &reason);
        e.wake();
        return;
    }
}

async fn attempt(
    inner: &Shared,
    generation: u64,
    item: Entry,
    last_try: bool,
) -> Result<(), Failure> {
    let (start, requested) = {
        let mut e = inner.lock();
        (e.prepared.take(), e.position)
    };
    let Start {
        pcm,
        track,
        key,
        local,
        expected,
        gain,
        seek,
    } = match start {
        Some(ready) => ready,
        None => prepare(inner, &item, requested, last_try).await?,
    };
    let (cache, settings, playback) = {
        let mut e = inner.lock();
        if e.generation != generation {
            return Ok(());
        }
        let alternate = policy(&item, &track, &e.s)?;
        if alternate && item.alternative.is_none() {
            e.notice("YouTube недоступен. Нашёл этот трек на SoundCloud");
        }
        let current = e.current.as_mut().unwrap();
        if alternate {
            current.alternative = Some(string(&track.meta, "url").to_owned());
        }
        current.fill(&track);
        current.gain = Some(gain);
        if expected > 0. {
            current.meta["duration"] = json!(expected);
        }
        e.position = seek;
        e.session += 1;
        e.sync_volume();
        if matches!(item.origin, Origin::Order(_)) && !string(&e.s, "device_stream").is_empty() {
            e.playback.require_stream();
        }
        (e.cache.clone(), e.s.clone(), e.playback.clone())
    };
    let notify = inner.clone();
    let play = pcm.play(
        playback.clone(),
        &settings,
        move |text| notify.lock().notice(text),
        || {
            let mut e = inner.lock();
            if e.generation == generation {
                e.draining = true;
                e.changed.notify_one();
            }
        },
    );
    tokio::pin!(play);
    // Do not open a second connection until the output receives audio.
    let first = async {
        playback.first_output().await;
        inner.lock().wake();
        timing(item.trace(), "first_output");
        cache.fetch(
            key.clone(),
            track.clone(),
            expected,
            settings["normalize"] == true,
        );
    };
    tokio::pin!(first);
    let probe = async {
        // Give the independent cache copy a head start. Ask for metadata in
        // parallel with playback if a duration is still missing.
        sleep(Duration::from_secs(2)).await;
        if let Some(copy) = cache.file(&key) {
            return Some(copy.seconds);
        }
        music::meta(string(&track.meta, "url"), string(&settings, "music_proxy"))
            .await
            .ok()
            .and_then(|v| v["duration"].as_f64())
    };
    tokio::pin!(probe);
    let mut probed = None;
    let mut started = false;
    let result = loop {
        tokio::select! {
            biased;
            _=&mut first, if !started=>started=true,
            result=&mut play=>break result,
            duration=&mut probe, if expected<=0. && probed.is_none()=>probed=Some(duration)
        }
    };
    if let Err(err) = result {
        if err.is::<crate::audio::StreamUnavailable>() {
            return Err(Failure::StreamDevice(err.to_string()));
        }
        if local && seek == 0. && playback.played() > 0. {
            cache.invalidate(&key);
        }
        return Err(Failure::Stream(err));
    }
    if expected <= 0. {
        let duration = if let Some(c) = cache.file(&key) {
            c.seconds
        } else {
            let from_site = match probed {
                Some(d) => d,
                None => probe.await,
            };
            cache
                .file(&key)
                .map(|c| c.seconds)
                .or(from_site)
                .unwrap_or_default()
        };
        if duration <= 0. {
            return Err(Failure::Stream(anyhow::anyhow!(
                "Площадка не подтвердила длительность трека"
            )));
        }
        let end = seek + playback.played();
        crate::media::check_duration(end, duration).map_err(Failure::Stream)?;
        if crate::media::check_duration(duration, end).is_err() {
            cache.invalidate(&key);
        }
    }
    Ok(())
}

pub(super) async fn play_current(inner: &Shared, generation: u64) {
    for number in 0..=RETRIES {
        if number > 0 {
            sleep(Duration::from_millis(if number == 1 { 350 } else { 1200 })).await;
        }
        let item = {
            let mut e = inner.lock();
            if e.generation != generation {
                return;
            }
            // The cache may have finished during the retry delay. Keep its stream
            // metadata for offline playback. Otherwise obtain a fresh signed URL.
            if number > 0
                && e.cache
                    .file(&e.current.as_ref().unwrap().audio_key())
                    .is_none()
            {
                e.current.as_mut().unwrap().ready = Ready::default();
            }
            e.current.clone().unwrap()
        };
        let outcome = attempt(inner, generation, item, number == RETRIES).await;
        {
            let mut e = inner.lock();
            if e.generation != generation {
                return;
            }
            match outcome {
                Ok(()) => e.finish(true),
                Err(Failure::Rejected(reason)) => e.failed(&reason),
                Err(Failure::StreamDevice(error)) => {
                    let pos = e.position + e.playback.resume_position();
                    e.paused = true;
                    e.interrupt(pos);
                    e.notice(format!(
                        "{error}. Заказ на паузе. Проверьте выход «На стрим» и нажмите ▶"
                    ));
                }
                Err(Failure::Stream(error)) => {
                    if e.retry(number, &error) {
                        continue;
                    }
                }
            }
        }
        return;
    }
}
