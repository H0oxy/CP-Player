use super::*;
use music::timing;

pub(super) struct Start {
    pcm: crate::media::Prepared,
    track: Arc<Track>,
    key: String,
    local: bool,
    expected: f64,
    gain: f64,
    live_gain: Option<crate::audio::LiveGain>,
    seek: f64,
}

fn policy(item: &Entry, track: &Track, expected: f64, settings: &Value) -> Result<bool, Failure> {
    let alternate = track.site == "soundcloud.com"
        && (music::fallback::youtube(item.url()) || item.meta["from_youtube"] == true);
    if alternate {
        music::fallback::recheck(track, settings, false)
            .map_err(|e| Failure::Rejected(e.to_string()))?;
    }
    if let Some(reason) = store::banned(settings, &item.meta) {
        return Err(Failure::Rejected(reason));
    }
    // Recheck the resolved recording before its first output. A resume is
    // not a new order. Never transfer counts to a different recording.
    if item.is_request() && item.heard == 0. {
        let mut meta = track.meta.clone();
        let url = string(&meta, "url");
        if item.url() == url || item.key() == url_key(url) {
            for key in ["view_count", "like_count"] {
                if meta[key].is_null() {
                    meta[key] = item.meta[key].clone();
                }
            }
        }
        let duration = meta["duration"].as_f64().unwrap_or_default();
        meta["duration"] = json!(duration.max(expected));
        music::recheck(item.url(), &meta, settings)
            .map_err(|e| Failure::Rejected(e.to_string()))?;
    } else if !alternate && let Some(reason) = store::banned(settings, &track.meta) {
        return Err(Failure::Rejected(reason));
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
    let original_key = item.audio_key();
    let cached = cache.file(&original_key);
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
        tokio::select! {
            biased;
            result = music::URGENT.scope(item.trace(), item.resolve(&settings, mode)) =>
                result.map_err(Failure::Stream)?,
            copy = cache.wait_for_file(&original_key) => {
                let _ = item.ready.set(Ok(copy.track.clone()));
                copy.track
            }
        }
    };
    let key = item.audio_key();
    let mut cached = cached.or_else(|| cache.file(&key));
    loop {
        let track = cached
            .as_ref()
            .map_or_else(|| track.clone(), |c| c.track.clone());
        let local = cached.is_some();
        let expected = cached.as_ref().map(|c| c.seconds).unwrap_or_else(|| {
            track.meta["duration"]
                .as_f64()
                .filter(|d| *d > 0.)
                .unwrap_or(item.duration())
        });
        policy(item, &track, expected, &settings)?;
        let seek = cached
            .as_ref()
            .map_or(requested, |c| requested.min((c.seconds - 0.5).max(0.)));
        // Keep the gain mode across seeks, order interruptions and reconnects.
        // A measured zero is different from a missing measurement.
        let (gain, live_gain) = if let Some(gain) = item.gain {
            (gain, item.live_gain.clone())
        } else if settings["normalize"] != true {
            (0., None)
        } else if let Some(gain) = cache.gain(&key) {
            (gain, None)
        } else {
            (0., Some(crate::audio::LiveGain::default()))
        };
        let source = Source {
            track: track.clone(),
            local: cached.map(|c| c.path),
            gain,
            expected,
        };
        // A speculative connection can stall even after the independent
        // download succeeds. Switch to the verified file without a retry delay.
        let pcm = tokio::select! {
            biased;
            result = cache.prepare(&key, &source, seek) => result,
            copy = cache.wait_for_file(&key), if !local => {
                cached = Some(copy);
                continue;
            }
        }
        .map_err(|err| {
            if local && seek == 0. {
                cache.invalidate(&key);
            }
            Failure::Stream(err)
        })?;
        timing(item.trace(), "first_pcm");
        return Ok(Start {
            pcm,
            track,
            key,
            local,
            expected,
            gain,
            live_gain,
            seek,
        });
    }
}

pub(super) async fn prepare_head(
    inner: &Shared,
    generation: u64,
    id: u64,
) -> Option<(Entry, Start)> {
    for number in 0..=RETRIES {
        if number > 0 {
            sleep(retry_delay(number)).await;
        }
        let (mut item, proxy) = {
            let e = inner.lock();
            if e.generation != generation || e.target() != Some(id) {
                return None;
            }
            let head = if let Some(choice) = &e.selection {
                &choice.item
            } else {
                e.immediate().unwrap()
            };
            (head.clone(), e.proxy.clone())
        };
        if number > 0 {
            item.ready = Ready::default();
        }
        let result = prepare(inner, &item, item.resume_at, number == RETRIES).await;
        let mut e = inner.lock();
        if proxy != string(&e.s, "music_proxy") {
            return None;
        }
        // The current song may have reached EOF while the request was in
        // flight. Only the run loop knows whether it promoted this exact item.
        if e.generation != generation {
            return result.ok().map(|start| (item, start));
        }
        if e.target() != Some(id) {
            return None;
        }
        let result = result.and_then(|start| {
            policy(&item, &start.track, start.expected, &e.s)?;
            Ok(start)
        });
        let reason = match result {
            Ok(start) => {
                if let Some(choice) = e.selection.take() {
                    if !e.valid_choice(&choice) {
                        e.wake();
                        return None;
                    }
                    e.activate(choice, false);
                } else {
                    e.play_now(id);
                }
                e.current.as_mut().unwrap().ready = item.ready;
                e.prepared = Some(start);
                return None;
            }
            Err(Failure::Stream(err)) if number < RETRIES && !err.is::<music::Unavailable>() => {
                continue;
            }
            Err(Failure::Stream(err)) => err.to_string(),
            Err(Failure::StreamDevice(reason) | Failure::Rejected(reason)) => reason,
        };
        if e.selection.is_some() {
            e.fail_choice(&reason);
            return None;
        }
        let rejected = e.remove_queued(id).unwrap();
        if matches!(rejected.origin, Origin::Test) {
            e.notice(format!("Не удалось воспроизвести тестовый заказ: {reason}"));
        } else {
            e.answer(&rejected, false, &reason);
        }
        e.wake();
        return None;
    }
    None
}

// EOF promoted the candidate while its stream was opening. Reuse that
// exact open, but do not hold up a later command or a route change.
pub(super) async fn continue_open(
    inner: &Shared,
    changed: &Notify,
    generation: u64,
    proxy: &str,
    mut pending: impl Future<Output = Option<(Entry, Start)>> + Unpin,
) {
    let valid = |e: &Engine| e.generation == generation && string(&e.s, "music_proxy") == proxy;
    let ready = loop {
        tokio::select! {
            _ = changed.notified() => if !valid(&inner.lock()) { return },
            result = &mut pending => break result,
        }
    };
    let mut e = inner.lock();
    if let Some((item, start)) = ready
        && valid(&e)
        && let Some(current) = &mut e.current
        && current.id == item.id
    {
        current.ready = item.ready;
        e.prepared = Some(start);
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
        live_gain,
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
        let alternate = policy(&item, &track, expected, &e.s)?;
        if alternate && item.alternative.is_none() {
            e.notice("YouTube недоступен. Нашёл этот трек на SoundCloud");
        }
        let current = e.current.as_mut().unwrap();
        if alternate {
            current.alternative = Some(string(&track.meta, "url").to_owned());
        }
        current.fill(&track);
        current.gain = Some(gain);
        current.live_gain = live_gain.clone();
        if expected > 0. {
            current.meta["duration"] = json!(expected);
        }
        if let Some(gain) = live_gain {
            e.playback.normalize_live(gain);
        }
        e.position = seek;
        e.session += 1;
        e.sync_volume();
        if item.is_request() && !string(&e.s, "device_stream").is_empty() {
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
    // Start the full cache download only after the output receives audio.
    let first = async {
        playback.first_output().await;
        {
            let mut e = inner.lock();
            if e.generation != generation {
                return;
            }
            if e.reconnecting {
                e.reconnecting = false;
                e.notice("Воспроизведение восстановлено");
            }
            e.wake();
        }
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

fn retry_delay(number: u8) -> Duration {
    Duration::from_millis(match number {
        0 => 0,
        1 => 350,
        2 => 1200,
        3 => 2000,
        4 => 4000,
        5 => 8000,
        _ => 15000,
    })
}

pub(super) async fn play_current(inner: &Shared, generation: u64) -> Option<(u64, u64)> {
    let mut number = 0;
    loop {
        if number > 0 {
            // The outer select drops this sleep (or a pending lookup) on
            // pause, skip, seek or a new selection.
            sleep(retry_delay(number)).await;
        }
        let item = {
            let mut e = inner.lock();
            if e.generation != generation {
                return None;
            }
            // The cache may have finished during the retry delay. Keep its stream
            // metadata for offline playback. Otherwise obtain a fresh signed URL.
            let current = e.current.as_ref().unwrap();
            // Verified direct files have a stable URL and a fixed demuxer.
            // Keep both on recovery instead of re-running catalogue extraction.
            if number > 0
                && !current
                    .track()
                    .is_some_and(|t| t.meta["direct_format"].is_string() && t.proxy == e.proxy)
                && e.cache.file(&current.audio_key()).is_none()
            {
                e.current.as_mut().unwrap().ready = Ready::default();
            }
            e.current.clone().unwrap()
        };
        let outcome = attempt(inner, generation, item, number == RETRIES).await;
        {
            let mut e = inner.lock();
            if e.generation != generation {
                return None;
            }
            match outcome {
                Ok(()) => {
                    let target = e
                        .target()
                        .filter(|_| e.selection.as_ref().is_none_or(|s| e.valid_choice(s)));
                    e.finish(true);
                    if let Some(token) = target {
                        if e.current.is_none() {
                            e.take_next();
                        }
                        return Some((token, e.generation));
                    }
                }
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
                    if e.playback.played() >= 3. {
                        number = 0;
                    }
                    if e.retry(number, &error) {
                        number = number.saturating_add(1);
                        continue;
                    }
                }
            }
        }
        return None;
    }
}

#[test]
fn playback_rechecks_the_resolved_order_and_keeps_only_matching_verified_counts() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let url = "https://rutube.ru/video/abcdef/";
    let mut item = app.inner.lock().entry(
        Origin::Order("o".into()),
        json!({"url":url,"duration":58.,"like_count":4,"view_count":50}),
        "viewer".into(),
    );
    let mut settings = json!({"music_sites":["rutube.ru","youtube.com","soundcloud.com"],
        "music_min_views":50,"music_min_likes":4,"music_max_minutes":1});
    let mut track = Track {
        initial: None,
        secondary: None,
        checked: Instant::now(),
        meta: json!({"url":url,"duration":58.}),
        site: "rutube.ru".into(),
        audio: music::Stream {
            url: String::new(),
            headers: String::new(),
        },
        video: None,
        proxy: String::new(),
    };
    // RuTube likes can come from a separate request during validation.
    assert!(policy(&item, &track, 58., &settings).is_ok());
    assert!(policy(&item, &track, 61., &settings).is_err());
    track.meta["duration"] = json!(61.);
    assert!(policy(&item, &track, 58., &settings).is_err());
    track.meta["duration"] = json!(58.);
    track.meta["like_count"] = json!(0);
    assert!(policy(&item, &track, 58., &settings).is_err());
    track.meta["like_count"] = Value::Null;
    settings["music_min_views"] = json!(51);
    assert!(policy(&item, &track, 58., &settings).is_err());
    settings["music_min_views"] = json!(50);
    settings["music_sites"] = json!(["youtube.com", "soundcloud.com"]);
    assert!(policy(&item, &track, 58., &settings).is_err());
    item.heard = 1.;
    assert!(policy(&item, &track, 58., &settings).is_ok());
    item.heard = 0.;
    item.meta["url"] = json!("https://www.youtube.com/watch?v=abcdef12345");
    track.site = "soundcloud.com".into();
    track.meta["url"] = json!("https://soundcloud.com/artist/song");
    assert!(policy(&item, &track, 58., &settings).is_err());
    track.meta["like_count"] = json!(4);
    track.meta["view_count"] = json!(50);
    assert!(matches!(policy(&item, &track, 58., &settings), Ok(true)));
}
