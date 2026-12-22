//! Crossfade only natural transitions between personal tracks. A prepared
//! candidate is speculative until the exact queue head is revalidated.
use super::*;
use crate::audio::{Output, crossfade::Plan};

impl Engine {
    pub fn reserve_mix(&self) {
        if let Some(item) = &self.current {
            self.playback.reserve_tail(seconds(item, &self.s));
        }
    }
}

pub(super) fn seconds(item: &Entry, settings: &Value) -> f64 {
    if item.is_request() {
        return 0.;
    }
    settings["crossfade_seconds"]
        .as_f64()
        .unwrap_or_default()
        .clamp(0., 10.)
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
            "crossfade_curve",
            "crossfade_bass",
            "crossfade_beat",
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
    playback: &Playback,
    length: f64,
) -> Option<(Entry, Start, Plan, Vec<u8>)> {
    let item = head(&mut inner.lock(), generation, settings)?;
    let mut start = prepare(inner, &item, 0., false).await.ok()?;
    // Short interludes still have an unblended middle and cannot stack
    // overlapping transitions on top of each other.
    let seconds = seconds(&item, settings)
        .min(length / 3.)
        .min(start.expected / 3.);
    if seconds < 0.4 {
        return None;
    }
    let bytes = start.pcm.head(seconds).await?;
    let plan = playback.plan_fade(&bytes, seconds, settings).await?;
    start.seek += plan.offset();
    start.pcm.skip_intro(plan.offset());
    Some((item, start, plan, bytes))
}

pub(super) async fn drain(
    inner: &Shared,
    generation: u64,
    settings: &Value,
    mut out: Output,
    playback: &Playback,
    length: f64,
) -> Result<bool> {
    let ready = tokio::select! {
        biased;
        done = out.finish() => return done.map(|()| false),
        prepared = candidate(inner,generation,settings,playback,length) => prepared,
    };
    if let Some((item, mut start, mut plan, bytes)) = ready {
        let mut e = inner.lock();
        if let Some(next) = head(&mut e, generation, settings)
            && same(&item, &next)
            && policy(&next, &start.track, start.expected, &e.s).is_ok()
        {
            let incoming = playback.successor();
            if let Some(gain) = &start.live_gain {
                incoming.normalize_live(gain.clone());
            }
            incoming.volume(
                e.s["volume_self"].as_f64().unwrap_or(0.5),
                e.s["volume_stream"].as_f64().unwrap_or(0.7),
            );
            let mut info = plan.info.take();
            if let Some((written, seconds)) = out.transition(incoming.clone(), plan, bytes) {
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
    out.finish().await.map(|()| false)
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
