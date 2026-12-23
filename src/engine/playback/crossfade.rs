//! Crossfade only natural transitions between personal tracks. A prepared
//! candidate is speculative until the exact queue head is revalidated.
use super::*;
use crate::audio::Output;
use crate::audio::crossfade::{CueHints, Reference};
use tokio::sync::oneshot;

// A manual Next can select the same recording while we are reading its
// intro or waiting for the mix point. Hand that decoder to prepare_head.
pub(in crate::engine) struct PendingMix {
    item: Entry,
    proxy: String,
    normalize: bool,
    request: oneshot::Sender<oneshot::Sender<Start>>,
}

impl Engine {
    pub(super) fn claim_mix(&mut self, item: &Entry) -> Option<oneshot::Receiver<Start>> {
        let pending = self.pending_mix.take_if(|mix| {
            same(&mix.item, item)
                && mix.proxy == self.proxy
                && mix.normalize == (self.s["normalize"] == true)
                && item.resume_at == 0.
                && item.heard == 0.
                && item.gain == mix.item.gain
        })?;
        let (send, receive) = oneshot::channel();
        pending.request.send(send).ok()?;
        Some(receive)
    }

    pub fn reserve_mix(&self) {
        if let Some(item) = &self.current {
            if self.auto_mix.is_some() {
                self.playback.reserve_tail(48.);
                return;
            }
            let mut window = reserve(item, &self.s);
            if smart(&self.s)
                && item.meta.get("spotify_mix").is_some()
                && let Some((p, i)) = self.lib.peek()
                && p.smart_mix()
                && let Some(cue) = Reference::pair(&item.meta, &p.tracks[i])
            {
                window = window.max(cue.reserve());
            }
            if window > 0. {
                // A saved playlist measurement is also a hint when the
                // current stream has no completed local copy yet.
                let saved = self.current_outro();
                let quiet = self.endings.seconds(&item.audio_key()).max(saved);
                window = window.max(quiet + seconds(item, &self.s) + 6.);
            }
            self.playback.reserve_tail(window);
        }
    }

    fn reference(&self, next: &Entry) -> Option<Reference> {
        let old = self.current.as_ref()?;
        let (Origin::Playlist(pid), Origin::Playlist(target)) = (&old.origin, &next.origin) else {
            return None;
        };
        if pid != target
            || !smart(&self.s)
            || !self.lib.get(pid)?.smart_mix()
            || old.audio_key() != old.key()
            || next.audio_key() != next.key()
        {
            return None;
        }
        Reference::pair(&old.meta, &next.meta)
    }

    pub(super) fn current_outro(&self) -> f64 {
        let Some(item) = &self.current else { return 0. };
        // A playlist can be measured or restored during this very song.
        // Read the same row as the dock without scanning a large list.
        if let Origin::Playlist(pid) = &item.origin
            && let Some(p) = self.lib.get(pid)
            && let Some(i) = p.pos.checked_sub(1)
            && let Some(row) = p.tracks.get(i).filter(|r| r["url"] == item.url())
        {
            return cue(item, &row["mix_outro"]);
        }
        cue(item, &item.meta["mix_outro"])
    }

    // Keep requests on their own device clocks through the last frame.
    // Explicit selections cut directly. Priority requests have a separate handoff.
    pub(super) fn soften_automatic_end(&self) {
        if self.target().is_none() && (!self.orders.is_empty() || self.lib.peek().is_some()) {
            self.playback.soften_end(self.switch_fade_ms());
        }
    }
}

// Preserve the on/off state of old profiles. Historical duration, curve
// and filter preferences no longer constrain automatic planning.
fn smart(settings: &Value) -> bool {
    settings["crossfade_seconds"].as_u64().unwrap_or_default() > 0
}

fn cue(item: &Entry, value: &Value) -> f64 {
    value
        .as_f64()
        .filter(|s| (0.15..=24.).contains(s))
        .filter(|_| !item.is_request() && item.audio_key() == item.key())
        .unwrap_or_default()
}

fn intro(item: &Entry) -> f64 {
    cue(item, &item.meta["mix_intro"])
}

fn head_seconds(smart: bool, duration: f64, budget: f64, expected: f64, intro: f64) -> f64 {
    let base = if smart {
        budget.min(crate::audio::crossfade::HEAD_SECONDS)
    } else {
        budget.min(duration + 5.)
    };
    if intro == 0. {
        return base;
    }
    // Read enough *past* the mark to verify the onset and mix audible
    // material. head_bytes adds another second and caps the allocation.
    base.max((intro + duration).min(expected - 1.25))
}

// A successor can supply enough decoded music for a blend long before
// its independent download completes. Only the download can set the
// duration here. A buffered prefix bounds this blend and nothing else.
async fn incoming_span(
    inner: &Shared,
    start: &mut Start,
    mark: f64,
    smart: bool,
    limit: f64,
) -> f64 {
    if start.expected > 0. {
        return start.expected;
    }
    let cache = inner.lock().cache.clone();
    let context = if smart {
        crate::audio::crossfade::HEAD_SECONDS
    } else {
        5.
    };
    let probe = context.max(mark + 3. * limit.min(5.));
    tokio::select! {
        biased;
        copy = cache.wait_for_file(&start.key) => {
            start.expected = copy.seconds;
            copy.seconds
        }
        Some(bytes) = start.pcm.head(probe, mark) => crate::audio::pcm_time(bytes.len()).0,
    }
}

pub(super) fn seconds(item: &Entry, settings: &Value) -> f64 {
    if item.is_request() {
        return 0.;
    }
    if smart(settings) {
        f64::from(crate::audio::crossfade::MAX_SECONDS)
    } else {
        settings["switch_fade_ms"]
            .as_u64()
            .unwrap_or_default()
            .min(5000) as f64
            / 1000.
    }
}

// Give a slow standby decoder a head start. In Smart mode also leave
// space for a quiet lead-in / runout without spending the actual blend.
pub(super) fn reserve(item: &Entry, settings: &Value) -> f64 {
    let overlap = seconds(item, settings);
    if overlap == 0. {
        0.
    } else if smart(settings) {
        crate::audio::crossfade::TAIL_SECONDS
    } else {
        overlap + 10.
    }
}

fn head(e: &mut Engine, generation: u64, settings: &Value) -> Option<Entry> {
    if e.generation != generation
        || e.paused
        || e.target().is_some()
        || [
            "device_self",
            "device_stream",
            "music_proxy",
            "normalize",
            "crossfade_seconds",
            "switch_fade_ms",
        ]
        .iter()
        .any(|k| e.s[*k] != settings[*k])
    {
        return None;
    }
    personal_next(e)
}

fn personal_next(e: &mut Engine) -> Option<Entry> {
    let item = if let Some(next) = e.auto_successor() {
        next.clone()
    } else if let Some(item) = e.orders.front() {
        item.clone()
    } else {
        let (p, i) = e.lib.peek()?;
        let pid = p.id.clone();
        e.predict_song(&pid, i)?
    };
    if e.current.as_ref()?.is_request()
        || item.is_request()
        || item.resume_at != 0.
        || item.heard != 0.
        || item.audio_key() == e.current.as_ref()?.audio_key()
    {
        return None;
    }
    Some(item)
}

// EOF can win even before the standby has opened. Mark only an eligible
// personal successor. A manual selection or interruption clears the mark.
pub(super) fn marked_successor(e: &mut Engine) -> bool {
    !e.paused
        && e.target().is_none()
        && e.current
            .as_ref()
            .is_some_and(|old| seconds(old, &e.s) > 0.)
        && personal_next(e).is_some_and(|item| intro(&item) > 0.)
}

pub(super) async fn apply_natural_intro(
    inner: &Shared,
    generation: u64,
    item: &Entry,
    start: &mut Start,
) {
    if start.continuation.is_some()
        || start.seek != 0.
        || item.heard != 0.
        || item.is_request()
        || start.key != item.key()
    {
        return;
    }
    let hints = CueHints {
        intro: intro(item),
        ..CueHints::default()
    };
    if hints.intro > 0. {
        // A late or partial standby must not hold up the next track for
        // a slow network. Cancellation keeps all PCM already read.
        let _ = tokio::time::timeout(
            Duration::from_millis(150),
            start.pcm.head(hints.intro, hints.intro),
        )
        .await;
    }
    let smart = {
        let e = inner.lock();
        if e.generation != generation || e.target().is_some() || seconds(item, &e.s) == 0. {
            return;
        }
        smart(&e.s)
    };
    let head = start.pcm.buffered_head();
    let bytes = hints.fallback_bytes(head, smart);
    if bytes > 0 {
        // The profile still describes the complete original recording.
        if let Some(tap) = &mut start.capture {
            tap.feed(&head[..bytes]);
        }
        start.seek += start.pcm.discard_intro(bytes);
    }
}

fn same(a: &Entry, b: &Entry) -> bool {
    match (&a.origin, &b.origin) {
        (Origin::Playlist(x), Origin::Playlist(y)) => x == y && a.url() == b.url(),
        _ => a.id == b.id && a.url() == b.url(),
    }
}

// Observe queue changes without consuming the playback loop's wake.
// Manual Next has its own channel to claim an in-flight decoder.
async fn head_changed(
    updates: &mut tokio::sync::watch::Receiver<()>,
    inner: &Shared,
    generation: u64,
    settings: &Value,
    expected: Option<&Entry>,
    reference: Option<Reference>,
) {
    while updates.changed().await.is_ok() {
        let mut e = inner.lock();
        if e.generation != generation {
            return;
        }
        if e.target().is_some() {
            continue;
        }
        match (expected, head(&mut e, generation, settings)) {
            (Some(old), Some(new))
                if same(old, &new)
                    && intro(old) == intro(&new)
                    && e.reference(&new) == reference => {}
            (None, None) => e.soften_automatic_end(),
            _ => break,
        }
    }
}

pub(super) async fn drain(
    inner: &Shared,
    generation: u64,
    settings: &Value,
    mut out: Output,
    playback: &Playback,
    length: f64,
) -> Result<bool> {
    let soften = || {
        let e = inner.lock();
        if e.generation == generation {
            e.soften_automatic_end();
        }
    };
    let mut updates = inner.lock().events.changes();
    loop {
        let (request, requested) = oneshot::channel();
        let (candidate, prepared, reference) = {
            let mut e = inner.lock();
            if e.generation != generation {
                return Ok(false);
            }
            e.soften_automatic_end();
            let item = head(&mut e, generation, settings);
            let prepared = item.as_ref().and_then(|next| e.auto_target(next));
            e.pending_mix = item
                .as_ref()
                .filter(|_| prepared.is_none())
                .map(|item| PendingMix {
                    item: item.clone(),
                    proxy: e.proxy.clone(),
                    normalize: settings["normalize"] == true,
                    request,
                });
            let reference = item.as_ref().and_then(|next| e.reference(next));
            (item, prepared, reference)
        };
        let changed = head_changed(
            &mut updates,
            inner,
            generation,
            settings,
            candidate.as_ref(),
            reference,
        );
        tokio::pin!(changed);
        // When the queue is empty or preparation fails, wait for a different
        // candidate or EOF. Repeated state notifications must not retry a URL.
        let (item, mut start, requested, planned) = tokio::select! {
            biased;
            done = out.finish() => return done.map(|()| false),
            _ = &mut changed => continue,
            Some(ready) = async {
                // Release a manual Next waiting on this channel if opening
                // the decoder fails, even while we keep watching the queue.
                let item = candidate.as_ref()?;
                if let Some(target) = prepared {
                    // Keep the open incoming source in the engine until the
                    // handoff. Pausing the lead-in cancels this wait only.
                    if !playback.can_overlap() {
                        return None;
                    }
                    playback.wait_fade(target).await;
                    let mut e = inner.lock();
                    if e.generation != generation { return None; }
                    let (start, plan) = e.take_auto(item)?;
                    return Some((item, start, requested, Some(plan)));
                }
                let start = prepare(inner, item, 0., false).await.ok()?;
                Some((item, start, requested, None))
            } => ready,
        };
        // Keep an unmodified start available for manual Next and for a
        // normal handoff if silence or a short clip rules out a mix.
        let plan = tokio::select! {
            biased;
            Ok(reply) = requested => {
                let _ = reply.send(start);
                return out.finish().await.map(|()| false);
            }
            done = out.finish() => {
                done?;
                if length > 0. {
                    crate::media::check_duration(playback.played(), length)?;
                }
                None
            }
            _ = &mut changed => continue,
            Some(plan) = async {
                if planned.is_some() {
                    return planned;
                }
                // Leave an unblended middle on short interludes.
                let smart = smart(settings);
                let limit = seconds(item, settings);
                let mark = intro(item);
                let span = incoming_span(inner, &mut start, mark, smart, limit).await;
                let budget = length.min(span) / 3.;
                let duration = limit.min(budget);
                let minimum = if smart { 0.4 } else { 0.05 };
                if duration < minimum {
                    return None;
                }
                let reference = reference.filter(|r| r.compatible(inner.lock().position + length));
                let hints = CueHints {
                    reference,
                    intro: mark,
                    outro: inner.lock().current_outro(),
                    incoming_seconds: span,
                };
                let bytes = if start.expected > 0. {
                    let head = head_seconds(smart, duration, budget, span, mark)
                        .max(reference.map_or(0., Reference::head));
                    start.pcm.head(head, mark).await?
                } else {
                    start.pcm.buffered_head()
                };
                if !playback.can_overlap() {
                    return None;
                }
                // Downsample the intro before plan_fade waits for the device cursor.
                // Keep the original capture empty: Next or EOF can still take this
                // decoder and feed the same bytes through normal playback.
                let mut capture = start.capture.as_ref().and_then(|_| {
                    inner.lock().profiles.capture(&start.key, start.expected)
                });
                if let Some(tap) = &mut capture {
                    tap.feed(bytes);
                }
                let window = if smart { budget } else { duration };
                let prepared = if smart && start.live_gain.is_none() {
                    let e = inner.lock();
                    e.current.as_ref().and_then(|a| e.prepared_mix(&a.meta, &item.meta, hints))
                } else {
                    None
                };
                let Some(plan) = playback.plan_fade(bytes, window, smart, start.live_gain.as_ref(), hints, prepared).await else {
                    soften();
                    return None;
                };
                start.capture = capture;
                Some(plan)
            } => Some(plan),
        };
        let finished = plan.is_none();
        {
            let mut e = inner.lock();
            let next = head(&mut e, generation, settings);
            if !finished
                && next.as_ref().is_none_or(|n| {
                    !same(item, n) || intro(item) != intro(n) || e.reference(n) != reference
                })
            {
                continue;
            }
            if let Some(next) = next
                && same(item, &next)
                && policy(&next, &start.track, start.expected, &e.s).is_ok()
            {
                let Some(mut plan) = plan else {
                    e.advance_mix(next);
                    e.current.as_mut().unwrap().ready = item.ready.clone();
                    e.natural_intro_for = e.current.as_ref().map(|current| current.id);
                    e.prepared = Some(start);
                    return Ok(true);
                };
                let bytes = start.pcm.take_head();
                let incoming = playback.successor();
                if let Some(gain) = &start.live_gain {
                    incoming.normalize_live(gain.clone());
                }
                incoming.volume(
                    e.s["volume_self"].as_f64().unwrap_or(0.5),
                    e.s["volume_stream"].as_f64().unwrap_or(0.7),
                );
                if let Some((written, seconds)) = out.transition(incoming.clone(), &mut plan, bytes)
                {
                    start.seek += plan.offset();
                    start.pcm.skip_intro(plan.offset());
                    let mut info = plan.info.take();
                    info["rev"] = json!(e.last_mix["rev"].as_u64().unwrap_or_default() + 1);
                    info["seconds"] = json!(seconds);
                    let previous = e.current.as_ref().unwrap();
                    info["title_out"] = json!(string(&previous.meta, "title"));
                    if let Origin::Playlist(pid) = &previous.origin {
                        info["playlist_out"] = json!(pid);
                        info["url_out"] = json!(previous.url());
                    }
                    info["title_in"] = json!(string(&next.meta, "title"));
                    e.advance_mix(next);
                    // A preview of a different pair may still be open. Bind
                    // the live graph to this exact playback occurrence.
                    info["eid_in"] = json!(e.current.as_ref().unwrap().id);
                    e.last_mix = info;
                    e.current.as_mut().unwrap().ready = item.ready.clone();
                    e.playback = incoming;
                    e.position = start.seek;
                    start.continuation = Some((out, written));
                    e.prepared = Some(start);
                    return Ok(true);
                }
            }
        }
        if !finished {
            soften();
            out.finish().await?;
        }
        return Ok(false);
    }
}

#[test]
fn newly_measured_playing_row_and_next_intro_supply_both_marks() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    let pid = e.lib.active.clone();
    let first = json!({"url":"https://example.test/a","duration":180.});
    let second = json!({"url":"https://example.test/b","duration":180.});
    e.lib.add(&pid, vec![first.clone(), second.clone()]);
    e.take_next();
    let url = e.current.as_ref().unwrap().url().to_owned();
    assert_eq!(e.current_outro(), 0.);
    let mut rows = vec![first, second];
    rows[0]["mix_outro"] = json!(8.6);
    rows[1]["mix_intro"] = json!(5.5);
    e.lib.apply_mix(&pid, rows, vec![0, 1], &url, false);
    e.s["crossfade_seconds"] = json!(12);
    assert_eq!(e.current_outro(), 8.6);
    assert!(marked_successor(&mut e));
    assert_eq!(intro(&personal_next(&mut e).unwrap()), 5.5);
    assert_eq!(head_seconds(true, 8., 8., 24., 5.5), 13.5);
    assert_eq!(head_seconds(false, 5., 8., 24., 5.5), 10.5);
    assert_eq!(head_seconds(true, 8., 8., 24., 0.), 8.);
    assert_eq!(head_seconds(true, 5., 5., 15., 13.), 13.75);
    e.s["crossfade_seconds"] = json!(0);
    e.s["switch_fade_ms"] = json!(0);
    assert!(!marked_successor(&mut e));
    e.s["crossfade_seconds"] = json!(12);
    assert!(e.skip_live());
    assert!(!marked_successor(&mut e));
    e.finish(true);
    assert!(e.natural_intro_for.is_none());
    assert_eq!(e.position, 0.);
}

#[test]
fn natural_intro_is_not_inherited_by_requests_alternates_or_a_later_selection() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    e.s["crossfade_seconds"] = json!(12);
    let item = |e: &mut Engine, origin, id| {
        e.entry(
            origin,
            json!({"url":format!("https://example.test/{id}"),"mix_intro":5.5}),
            String::new(),
        )
    };
    let first = item(&mut e, Origin::Manual, 1);
    let mut second = item(&mut e, Origin::Manual, 2);
    second.alternative = Some("https://example.test/alternate".into());
    assert_eq!(intro(&second), 0.);
    let request = item(&mut e, Origin::Test, 3);
    assert_eq!(intro(&request), 0.);
    e.select_entry(first, 0.);
    e.orders.push_back(request);
    assert!(!marked_successor(&mut e));
    e.orders.clear();
    second.alternative = None;
    second.heard = 10.;
    e.orders.push_back(second);
    assert!(!marked_successor(&mut e));
    e.natural_intro_for = e.current.as_ref().map(|item| item.id);
    e.interrupt(1.);
    assert!(e.natural_intro_for.is_none());
}

#[test]
fn legacy_limits_do_not_force_smart_mix_or_shorten_plain_fades() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    let song = e.entry(
        Origin::Manual,
        json!({"url":"https://example.test/a"}),
        String::new(),
    );
    let mut settings = json!({"crossfade_seconds":1,"crossfade_beat":false,"crossfade_curve":"linear","switch_fade_ms":5000});
    assert!(smart(&settings));
    assert_eq!(seconds(&song, &settings), 12.);
    assert!(reserve(&song, &settings) >= 25.);
    settings["crossfade_seconds"] = json!(0);
    assert!(!smart(&settings));
    assert_eq!(seconds(&song, &settings), 5.);
    assert!(reserve(&song, &settings) >= 10.);
}

#[test]
fn only_the_matching_manual_start_can_claim_a_mix() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    let item = e.entry(
        Origin::Manual,
        json!({"url":"https://example.test/a"}),
        String::new(),
    );
    let (request, mut requested) = oneshot::channel();
    e.pending_mix = Some(PendingMix {
        item: item.clone(),
        proxy: e.proxy.clone(),
        normalize: true,
        request,
    });
    let mut other = item.clone();
    other.id += 1;
    assert!(e.claim_mix(&other).is_none());
    other.id = item.id;
    other.resume_at = 0.5;
    assert!(e.claim_mix(&other).is_none());
    e.s["normalize"] = json!(false);
    assert!(e.claim_mix(&item).is_none());
    e.s["normalize"] = json!(true);
    let _waiting = e.claim_mix(&item).unwrap();
    assert!(requested.try_recv().is_ok());
    assert!(e.claim_mix(&item).is_none());
}

#[test]
fn never_crossfade_viewer_audio_or_commit_a_changed_candidate() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = crate::App::new(dir.path());
    let mut e = app.inner.lock();
    e.s["crossfade_seconds"] = json!(6);
    e.s["orders_first"] = json!(false);
    let settings = e.s.clone();
    for (i, origin) in [
        Origin::Test,
        Origin::Order("o".into()),
        Origin::Donation(Donation {
            label: "donor".into(),
            test: false,
        }),
    ]
    .into_iter()
    .enumerate()
    {
        let song = e.entry(
            Origin::Manual,
            json!({"url":"https://example.test/a"}),
            String::new(),
        );
        let order = e.entry(
            origin,
            json!({"url":format!("https://example.test/{i}")}),
            "viewer".into(),
        );
        assert_eq!(seconds(&order, &settings), 0.);
        e.select_entry(song.clone(), 0.);
        e.orders.push_back(order.clone());
        let generation = e.generation;
        assert!(head(&mut e, generation, &settings).is_none());
        e.orders.clear();
        e.select_entry(order, 0.);
        e.orders.push_back(song);
        let generation = e.generation;
        assert!(head(&mut e, generation, &settings).is_none());
        e.orders.clear();
    }
    let song = e.entry(
        Origin::Manual,
        json!({"url":"https://example.test/a"}),
        String::new(),
    );
    e.select_entry(song, 0.);
    for url in ["https://example.test/b", "https://example.test/c"] {
        let entry = e.entry(Origin::Manual, json!({"url":url}), String::new());
        e.orders.push_back(entry);
    }
    let generation = e.generation;
    let planned = head(&mut e, generation, &settings).unwrap();
    e.orders.swap(0, 1);
    assert!(!same(
        &planned,
        &head(&mut e, generation, &settings).unwrap()
    ));
    e.s["crossfade_seconds"] = json!(0);
    assert!(head(&mut e, generation, &settings).is_none());
    e.s = settings.clone();
    e.command(&json!({"cmd":"seek","t":1.}));
    assert!(head(&mut e, generation, &settings).is_none());
    assert_eq!(e.orders.len(), 2);
    assert!(replies.try_recv().is_err());
}
