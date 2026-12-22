//! Crossfade only natural transitions between personal tracks. A prepared
//! candidate is speculative until the exact queue head is revalidated.
use super::*;
use crate::audio::Output;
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
            self.playback.reserve_tail(reserve(item, &self.s));
        }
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
        overlap + 6.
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
    let item = if let Some(item) = e.orders.front() {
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

fn same(a: &Entry, b: &Entry) -> bool {
    match (&a.origin, &b.origin) {
        (Origin::Playlist(x), Origin::Playlist(y)) => x == y && a.url() == b.url(),
        _ => a.id == b.id && a.url() == b.url(),
    }
}

async fn candidate(
    inner: &Shared,
    generation: u64,
    settings: &Value,
) -> Option<(Entry, Start, oneshot::Receiver<oneshot::Sender<Start>>)> {
    let (request, requested) = oneshot::channel();
    let item = {
        let mut e = inner.lock();
        let item = head(&mut e, generation, settings)?;
        e.pending_mix = Some(PendingMix {
            item: item.clone(),
            proxy: e.proxy.clone(),
            normalize: settings["normalize"] == true,
            request,
        });
        item
    };
    let start = prepare(inner, &item, 0., false).await.ok()?;
    Some((item, start, requested))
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
    soften();
    let ready = tokio::select! {
        biased;
        done = out.finish() => return done.map(|()| false),
        prepared = candidate(inner,generation,settings) => prepared,
    };
    let Some((item, mut start, requested)) = ready else {
        return out.finish().await.map(|()| false);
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
        Some(plan) = async {
            // Leave an unblended middle on short interludes.
            let smart = smart(settings);
            let budget = length.min(start.expected) / 3.;
            let duration = seconds(&item, settings).min(budget);
            let minimum = if smart { 0.4 } else { 0.05 };
            if duration < minimum {
                return None;
            }
            let head = if smart { budget.min(crate::audio::crossfade::HEAD_SECONDS) } else { duration };
            let bytes = start.pcm.head(head).await?;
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
            let Some(plan) = playback.plan_fade(bytes, window, smart).await else {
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
        if let Some(next) = head(&mut e, generation, settings)
            && same(&item, &next)
            && policy(&next, &start.track, start.expected, &e.s).is_ok()
        {
            let Some(mut plan) = plan else {
                e.finish(true);
                e.take_next();
                e.current.as_mut().unwrap().ready = item.ready;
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
            if let Some((written, seconds)) = out.transition(incoming.clone(), &mut plan, bytes) {
                start.seek += plan.offset();
                start.pcm.skip_intro(plan.offset());
                let mut info = plan.info.take();
                info["seconds"] = json!(seconds);
                info["title_out"] = json!(string(&e.current.as_ref().unwrap().meta, "title"));
                info["title_in"] = json!(string(&next.meta, "title"));
                e.last_mix = info;
                e.finish(true);
                e.take_next();
                e.current.as_mut().unwrap().ready = item.ready;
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
    Ok(false)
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
