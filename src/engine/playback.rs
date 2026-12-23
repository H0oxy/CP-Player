use super::*;
use music::timing;

mod auto;
mod crossfade;
pub(super) use auto::AutoMix;
pub(crate) use auto::AutoSource;
mod endings;
pub(super) use crossfade::PendingMix;
pub(super) use endings::Endings;

pub(super) struct Start {
    capture: Option<super::harmonic::Capture>,
    pcm: crate::media::Prepared,
    continuation: Option<(crate::audio::Output, usize)>,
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
    let (cache, settings, login) = {
        let e = inner.lock();
        // Only the active personal track can use a previously approved session.
        // Pending orders and speculative preloads always stay anonymous.
        let login = e
            .youtube_source
            .as_ref()
            .filter(|_| {
                !item.is_request()
                    && (e.current.as_ref().is_some_and(|cur| cur.id == item.id)
                        || e.selection.as_ref().is_some_and(|s| s.item.id == item.id))
                    && e.proxy == string(&e.s, "music_proxy")
                    && music::youtube::watch_url(item.url()).is_some()
            })
            .map(Arc::downgrade)
            .unwrap_or_default();
        (e.cache.clone(), e.s.clone(), login)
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
            result = music::URGENT.scope(item.trace(), item.resolve(&settings, mode, login)) =>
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
        let known = track.meta["duration"]
            .as_f64()
            .filter(|d| *d > 0.)
            .unwrap_or(item.duration());
        if let Some(copy) = &cached
            && known > 0.
            && crate::media::check_duration(copy.seconds, known).is_err()
        {
            // A download can finish after a later metadata probe exposed
            // the true duration. Never seek into a known partial recording.
            cache.invalidate(&key);
            cached = None;
        }
        let local = cached.is_some();
        let expected = cached.as_ref().map_or(known, |c| c.seconds);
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
        // A cold order may have no copy in flight. If YouTube stalls before
        // the first frame, start its usual download early. fetch() reuses
        // any existing job and the faster of the two paths still wins.
        let file = async {
            if key.starts_with("yt:") {
                match tokio::time::timeout(Duration::from_millis(750), cache.wait_for_file(&key))
                    .await
                {
                    Ok(copy) => return copy,
                    Err(_) => cache.fetch(
                        key.clone(),
                        track.clone(),
                        expected,
                        settings["normalize"] == true,
                    ),
                }
            }
            cache.wait_for_file(&key).await
        };
        let pcm = tokio::select! {
            biased;
            result = cache.prepare(&key, &source, seek) => result,
            copy = file, if !local => {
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
            capture: if requested == 0. {
                inner.lock().profiles.capture(&key, expected)
            } else {
                None
            },
            pcm,
            continuation: None,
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
    let mut number = 0;
    let mut transient = false;
    loop {
        if number > 0 {
            wait_retry(inner, generation, number, true).await;
        }
        let (mut item, proxy, pending_mix) = {
            let mut e = inner.lock();
            if e.generation != generation || e.target() != Some(id) {
                return None;
            }
            let head = if let Some(choice) = &e.selection {
                &choice.item
            } else {
                e.immediate().unwrap()
            };
            let item = head.clone();
            let pending = e.claim_mix(&item);
            (item, e.proxy.clone(), pending)
        };
        if number > 0 && !verified_file(&item, &proxy) {
            item.ready = Ready::default();
        }
        let result = if let Some(pending) = pending_mix
            && let Ok(start) = pending.await
        {
            Ok(start)
        } else {
            prepare(
                inner,
                &item,
                item.resume_at,
                number == RETRIES && !transient,
            )
            .await
        };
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
                    let fade = e.playback.priority_fade(
                        e.switch_fade_ms(),
                        start.expected - start.seek,
                        start.live_gain.as_ref(),
                    );
                    e.play_now(id);
                    e.playback.start_priority(fade);
                }
                e.current.as_mut().unwrap().ready = item.ready;
                e.prepared = Some(start);
                return None;
            }
            Err(Failure::Stream(err)) => {
                if err.is::<music::YoutubeVerification>() && e.challenge_selection() {
                    return None;
                }
                transient = music::connection_lost(&err);
                if transient || (number < RETRIES && music::can_retry(&err)) {
                    if number == RETRIES {
                        e.notice(crate::i18n::text(
                            "Нет связи с площадкой. Следующий трек остаётся в очереди",
                            "Lost connection to the source. The next track is still in the queue",
                        ));
                    }
                    number = number.saturating_add(1);
                    continue;
                }
                err.to_string()
            }
            Err(Failure::StreamDevice(reason) | Failure::Rejected(reason)) => reason,
        };
        if e.selection.is_some() {
            e.fail_choice(&reason);
            return None;
        }
        let rejected = e.remove_queued(id).unwrap();
        if matches!(rejected.origin, Origin::Test) {
            e.notice(crate::tr!(
                "Не удалось воспроизвести тестовый заказ: {reason}",
                "Could not play the test request: {reason}"
            ));
        } else {
            e.answer(&rejected, false, &reason);
        }
        e.wake();
        return None;
    }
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
    let (start, requested, natural) = {
        let mut e = inner.lock();
        (
            e.prepared.take(),
            e.position,
            e.natural_intro_for == Some(item.id),
        )
    };
    let mut start = match start {
        Some(ready) => ready,
        None => prepare(inner, &item, requested, last_try).await?,
    };
    if natural {
        crossfade::apply_natural_intro(inner, generation, &item, &mut start).await;
    }
    let Start {
        mut capture,
        pcm,
        continuation,
        track,
        key,
        local,
        expected,
        gain,
        live_gain,
        seek,
    } = start;
    let (cache, settings, playback) = {
        let mut e = inner.lock();
        if e.generation != generation {
            return Ok(());
        }
        e.natural_intro_for = None;
        let alternate = policy(&item, &track, expected, &e.s)?;
        if alternate && item.alternative.is_none() {
            e.notice(crate::i18n::text(
                "YouTube недоступен. Нашёл этот трек на SoundCloud",
                "YouTube is unavailable. Found this track on SoundCloud",
            ));
        }
        let same_route = track.proxy == e.proxy;
        let current = e.current.as_mut().unwrap();
        if alternate {
            current.alternative = Some(string(&track.meta, "url").to_owned());
        }
        // The cache may have refreshed an expired stream. Use its matching
        // video too, without replacing a newer lookup or changing routes.
        if local
            && same_route
            && url_key(string(&track.meta, "url")) == key
            && current
                .track()
                .is_none_or(|old| track.checked > old.checked)
        {
            current.ready = Arc::new(OnceCell::new_with(Some(Ok(track.clone()))));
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
    let notify = Arc::downgrade(inner);
    let backup = crate::media::Backup {
        cache: &cache,
        key: &key,
        gain,
        probed: Default::default(),
    };
    let confirmed = Notify::new();
    let play = async {
        inner.lock().reserve_mix();
        let mut out = pcm
            .play(
                playback.clone(),
                &settings,
                move |text| {
                    if let Some(inner) = notify.upgrade() {
                        inner.lock().notice(text);
                    }
                },
                &backup,
                continuation,
                |bytes| {
                    if let Some(tap) = &mut capture {
                        tap.feed(bytes)
                    }
                },
            )
            .await?;
        let mut length = expected;
        if length <= 0. {
            // A successful decoder EOF by itself may be a short transfer.
            // Accept late metadata or a verified cache copy while the last
            // frames are still playing, without delaying the output.
            length = backup.duration();
            if length <= 0. {
                inner.lock().soften_automatic_end();
                loop {
                    tokio::select! {
                        done = out.finish() => {
                            done?;
                            return Ok(false);
                        }
                        _ = confirmed.notified(), if backup.probed.get().is_none() => {}
                        _ = cache.wait_for_file(&key) => {}
                    }
                    length = backup.duration();
                    if length > 0. {
                        break;
                    }
                }
            }
            // If late confirmation exposes a short stream, let all the
            // validated frames play before retrying from the device cursor.
            let decoded = seek + playback.decoded();
            if let Err(error) = crate::media::check_duration(decoded, length) {
                out.finish().await?;
                return Err(error);
            }
            // A shorter estimate must not shorten the measured profile or
            // the overlap budget when the live decoder reached further.
            length = length.max(decoded);
        }
        if let Some(tap) = capture.take() {
            let db = inner.lock().profiles.clone();
            db.learn(key.clone(), length, tap);
        }
        let mix_settings = {
            let mut e = inner.lock();
            if e.generation != generation {
                return Ok(true);
            }
            if expected <= 0. {
                e.current.as_mut().unwrap().meta["duration"] = json!(length);
            }
            e.draining = true;
            e.changed.notify_one();
            let mix = (e.auto_mix.is_some() || crossfade::seconds(&item, &e.s) > 0.)
                && ["device_self", "device_stream", "music_proxy"]
                    .iter()
                    .all(|k| e.s[*k] == settings[*k]);
            if !mix {
                e.soften_automatic_end();
            }
            mix.then(|| e.s.clone())
        };
        if let Some(mix) = mix_settings {
            if crossfade::drain(inner, generation, &mix, out, &playback, length - seek).await? {
                if expected <= 0.
                    && let Some(copy) = cache.file(&key)
                    && crate::media::check_duration(copy.seconds, length).is_err()
                {
                    cache.invalidate(&key);
                }
                return Ok(true);
            }
        } else {
            out.finish().await?;
        }
        crate::media::check_duration(seek + playback.played(), length)?;
        Ok(false)
    };
    tokio::pin!(play);
    // Fast starts defer the full download until the first output. A slow
    // YouTube open may already have started the same job in prepare().
    let first = async {
        playback.first_output().await;
        {
            let mut e = inner.lock();
            if e.generation != generation {
                return;
            }
            if e.reconnecting {
                e.reconnecting = false;
                e.notice(crate::i18n::text(
                    "Воспроизведение восстановлено",
                    "Playback restored",
                ));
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
        tokio::select! {
            copy = cache.wait_for_file(&key) => return Some(copy.seconds),
            _ = sleep(Duration::from_secs(2)) => {}
        }
        music::meta(string(&track.meta, "url"), string(&settings, "music_proxy"))
            .await
            .ok()
            .and_then(|v| v["duration"].as_f64())
            .filter(|seconds| *seconds > 0.)
    };
    tokio::pin!(probe);
    let mut started = false;
    let result: Result<bool> = loop {
        tokio::select! {
            biased;
            _=&mut first, if !started=>started=true,
            result=&mut play=>break result,
            duration=&mut probe, if expected<=0. && backup.probed.get().is_none()=> {
                let _ = backup.probed.set(duration);
                confirmed.notify_one();
                if let Some(seconds) = duration {
                    let mut e = inner.lock();
                    if e.generation == generation && let Some(current) = &mut e.current {
                        current.meta["duration"] = json!(seconds);
                    }
                }
            }
        }
    };
    if let Some(seconds) = backup.probed.get().copied().flatten()
        && let Some(copy) = cache.file(&key)
        && crate::media::check_duration(copy.seconds, seconds).is_err()
    {
        cache.invalidate(&key);
    }
    if matches!(result, Ok(true)) {
        // The handoff has already verified the full source including
        // unplayed trailer frames. The old device clock stops at the join.
        return Ok(());
    }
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
        if backup.probed.get().is_none() && cache.file(&key).is_none() {
            let _ = backup.probed.set(probe.await);
        }
        let duration = backup.duration();
        if duration <= 0. {
            return Err(Failure::Stream(anyhow::anyhow!(crate::i18n::text(
                "Площадка не подтвердила длительность трека",
                "The source did not confirm the track duration"
            ))));
        }
        let end = seek + playback.played();
        crate::media::check_duration(end, duration).map_err(Failure::Stream)?;
        if let Some(copy) = cache.file(&key)
            && crate::media::check_duration(copy.seconds, end).is_err()
        {
            cache.invalidate(&key);
        }
    }
    Ok(())
}

fn verified_file(item: &Entry, proxy: &str) -> bool {
    item.track()
        .is_some_and(|t| t.meta["direct_format"].is_string() && t.proxy == proxy)
}

// Do not carry a sleeping retry across EOF or wait out a network
// backoff after an independently validated copy has already arrived.
async fn wait_retry(inner: &Shared, generation: u64, number: u8, pending: bool) {
    let (cache, key, interrupted) = {
        let e = inner.lock();
        if e.generation != generation {
            return;
        }
        let target = if pending {
            e.selection
                .as_ref()
                .map(|s| &s.item)
                .or_else(|| e.immediate())
        } else {
            e.current.as_ref()
        };
        let Some(item) = target else { return };
        (
            e.cache.clone(),
            item.audio_key(),
            e.interrupted.clone().notified_owned(),
        )
    };
    tokio::select! {
        _ = cache.wait_for_file(&key) => {}
        _ = interrupted => {}
        _ = sleep(retry_delay(number)) => {}
    }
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
    let mut transient = false;
    loop {
        if number > 0 {
            // The outer select drops this sleep (or a pending lookup) on
            // pause, skip, seek or a new selection.
            wait_retry(inner, generation, number, false).await;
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
                && !verified_file(current, &e.proxy)
                && e.cache.file(&current.audio_key()).is_none()
            {
                e.current.as_mut().unwrap().ready = Ready::default();
            }
            e.current.clone().unwrap()
        };
        let outcome = attempt(inner, generation, item, number == RETRIES && !transient).await;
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
                    let marked = target.is_none() && crossfade::marked_successor(&mut e);
                    e.finish(true);
                    if let Some(token) = target {
                        if e.current.is_none() {
                            e.take_next();
                        }
                        return Some((token, e.generation));
                    }
                    if marked && e.current.is_none() {
                        e.take_next();
                        e.natural_intro_for = e.current.as_ref().map(|current| current.id);
                    }
                }
                Err(Failure::Rejected(reason)) => e.failed(&reason),
                Err(Failure::StreamDevice(error)) => {
                    let pos = e.position + e.playback.resume_position();
                    e.paused = true;
                    e.interrupt(pos);
                    e.notice(crate::tr!(
                        "{error}. Заказ на паузе. Проверьте выход «На стрим» и нажмите ▶",
                        "{error}. Request paused. Check the stream output and press ▶"
                    ));
                }
                Err(Failure::Stream(error)) => {
                    if e.playback.played() >= 3. {
                        number = 0;
                    }
                    if e.retry(number, &error) {
                        transient = music::connection_lost(&error);
                        number = number.saturating_add(1);
                        continue;
                    }
                }
            }
        }
        return None;
    }
}

#[tokio::test]
async fn natural_end_does_not_inherit_the_previous_network_timer() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let generation = {
        let mut e = app.inner.lock();
        let a = e.entry(
            Origin::Manual,
            json!({"url":"https://example.test/a"}),
            String::new(),
        );
        let b = e.entry(
            Origin::Manual,
            json!({"url":"https://example.test/b"}),
            String::new(),
        );
        e.select_entry(a, 0.);
        e.orders.push_back(b);
        assert!(e.skip_live());
        e.generation
    };
    let waiting = wait_retry(&app.inner, generation, 7, true);
    tokio::pin!(waiting);
    assert!(futures_util::poll!(&mut waiting).is_pending());
    app.inner.lock().finish(true);
    assert!(futures_util::poll!(&mut waiting).is_ready());
    assert_eq!(
        app.inner.lock().current.as_ref().unwrap().url(),
        "https://example.test/b"
    );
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
