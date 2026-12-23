//! Read-only graphs and explicit playback share the same two open decoders.
//! The client identifies a pair, but only the library supplies sources.
use super::{Engine, Json, Server, Value, error, json, response, restarted, text};
use crate::{
    audio::{
        LiveGain,
        crossfade::{CueHints, Plan, Reference, render_preview},
        pcm_bytes, pcm_time,
    },
    engine::AutoSource,
    i18n,
    media::{Cache, Cached, Source, check_duration},
    music, store,
};
use parking_lot::Mutex;
use std::{sync::Arc, time::Duration};
use tokio::sync::Semaphore;

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq)]
struct Pair {
    rows: [Value; 2],
    settings: Value,
}

impl Pair {
    fn select(e: &Engine, d: &Value) -> Option<Self> {
        let playlist = e.lib.get(d["pid"].as_str()?)?;
        if !playlist.smart_mix() || playlist.tracks.len() < 2 {
            return None;
        }
        let i = usize::try_from(d["index"].as_u64()?).ok()?;
        let from = playlist.tracks.get(i)?;
        let to = &playlist.tracks[(i + 1) % playlist.tracks.len()];
        if from["url"] != d["from"].as_str()? || to["url"] != d["to"].as_str()? {
            return None;
        }
        let mut settings = Server::route(e);
        settings["normalize"] = e.s["normalize"].clone();
        settings["blacklist"] = e.s["blacklist"].clone();
        Some(Self {
            rows: [from.clone(), to.clone()],
            settings,
        })
    }
}

struct Ready {
    sources: [AutoSource; 2],
    plan: Plan,
}

// Keep at most one graph's pipes hot for a short time. Foreground
// clicks have a separate lane so a slow speculative lookup cannot
// block them. Superseded clicks are cancelled before committing.
#[derive(Clone)]
pub(super) struct Previews {
    last: Arc<Mutex<Option<(Pair, Ready, std::time::Instant)>>>,
    manual: Arc<Semaphore>,
    clicks: tokio::sync::watch::Sender<()>,
}

impl Default for Previews {
    fn default() -> Self {
        Self {
            last: Default::default(),
            manual: Arc::new(Semaphore::new(1)),
            clicks: tokio::sync::watch::channel(()).0,
        }
    }
}

impl Previews {
    fn warm(&self, pair: Pair, ready: Ready) {
        let when = std::time::Instant::now();
        let ttl = if ready.sources[1].source.local.is_some() {
            60
        } else {
            12
        };
        *self.last.lock() = Some((pair, ready, when));
        let last = Arc::downgrade(&self.last);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(ttl)).await;
            if let Some(last) = last.upgrade() {
                last.lock().take_if(|(_, _, stamp)| *stamp == when);
            }
        });
    }
}

fn known_duration(row: &Value, meta: &Value) -> f64 {
    meta["duration"]
        .as_f64()
        .filter(|v| *v > 0.)
        .or_else(|| row["duration"].as_f64())
        .unwrap_or_default()
}

async fn decode(
    row: &Value,
    settings: &Value,
    cache: &Cache,
    cached: Option<Cached>,
    outgoing: bool,
) -> Option<AutoSource> {
    let url = row["url"].as_str()?;
    let (track, local, measured) = match cached {
        Some(file) => (file.track, Some(file.path), Some(file.seconds)),
        None => {
            let track = if let Some(mut track) = music::direct::playlist(url, settings).await {
                track.initial = None;
                track
            } else {
                music::analysis_track(url, text(&settings["music_proxy"]))
                    .await
                    .ok()?
            };
            (Arc::new(track), None, None)
        }
    };
    if store::banned(settings, &track.meta).is_some() {
        return None;
    }
    let known = known_duration(row, &track.meta);
    if let Some(seconds) = measured
        && known > 0.
    {
        check_duration(seconds, known).ok()?;
    }
    let expected = measured.unwrap_or(known);
    let gain = if settings["normalize"] == true {
        cache.gain(&store::url_key(url))
    } else {
        Some(0.)
    };
    let source = Source {
        track,
        local,
        gain: gain.unwrap_or_default(),
        expected,
    };
    AutoSource::window(source, outgoing, gain.is_none().then(LiveGain::default)).await
}

fn stale() -> Json<Value> {
    error(i18n::text(
        "Плейлист изменился. Выберите переход ещё раз",
        "The playlist changed. Select the transition again",
    ))
}

pub(super) async fn show(server: &Server, d: &Value) -> Json<Value> {
    let (pair, cache) = {
        let e = server.app.inner.lock();
        if d["instance"] != e.instance {
            return error(restarted());
        }
        let Some(pair) = Pair::select(&e, d) else {
            return stale();
        };
        (pair, e.cache.clone())
    };
    let [a, b] = &pair.rows;
    for row in [a, b] {
        if music::allow(text(&row["url"]), &pair.settings).is_err()
            || store::banned(&pair.settings, row).is_some()
        {
            return error(i18n::text(
                "Трек недоступен для прослушивания",
                "Track unavailable for preview",
            ));
        }
    }
    let play = d["cmd"] == "play_transition";
    let previews = &server.previews;
    let (generation, mut newer, prepared) = {
        let mut e = server.app.inner.lock();
        if Pair::select(&e, d).as_ref() != Some(&pair) {
            return stale();
        }
        // A click pauses playback, which clears the queue lookahead.
        // Capture the immutable plan before that cancellation.
        let prepared = e.prepared_mix(
            a,
            b,
            CueHints {
                reference: Reference::pair(a, b),
                intro: b["mix_intro"].as_f64().unwrap_or_default(),
                outro: a["mix_outro"].as_f64().unwrap_or_default(),
                ..Default::default()
            },
        );
        let generation = play.then(|| {
            previews.clicks.send_replace(());
            e.pause_for_auto()
        });
        (generation, previews.clicks.subscribe(), prepared)
    };
    let commit = |ready: Ready| {
        let mut e = server.app.inner.lock();
        if Pair::select(&e, d).as_ref() != Some(&pair) {
            return stale();
        }
        let mut data = json!({"preview": ready.plan.info});
        if let Some(token) = generation {
            let Some(id) = e.play_transition(
                token,
                text(&d["pid"]),
                d["index"].as_u64().unwrap() as usize,
                ready.sources,
                ready.plan,
            ) else {
                return error(i18n::text("Воспроизведение изменилось", "Playback changed"));
            };
            data["eid"] = id.into();
        } else {
            previews.warm(pair.clone(), ready);
        }
        response(data)
    };
    let hit = {
        let mut last = previews.last.lock();
        if !play
            && let Some((key, ready, _)) = last.as_ref()
            && key == &pair
        {
            return response(json!({"preview":ready.plan.info}));
        }
        last.take_if(|(key, _, _)| key == &pair)
    };
    if let Some((_, ready, _)) = hit {
        return commit(ready);
    }
    let [left, right] = [a, b].map(|row| cache.file(&store::url_key(text(&row["url"]))));
    // Keep decode's resolved-track checks when returning a graph without opening FFmpeg.
    if !play
        && let Some(warm) = &prepared
        && [(a, &left), (b, &right)].iter().all(|(row, copy)| {
            copy.as_ref().is_some_and(|file| {
                let known = known_duration(row, &file.track.meta);
                store::banned(&pair.settings, &file.track.meta).is_none()
                    && (known <= 0. || check_duration(file.seconds, known).is_ok())
            })
        })
    {
        return response(json!({"preview":warm.plan.info}));
    }
    if !play && d["auto"] == true && (left.is_none() || right.is_none()) {
        return Json(json!({"ok":false, "pending":true}));
    }
    let slot = if play {
        previews.manual.clone().acquire_owned().await.unwrap()
    } else if let Ok(slot) = server.preview_slot.clone().try_acquire_owned() {
        slot
    } else {
        return response(json!({"busy":true, "error":i18n::text(
            "Готовится другой переход", "Another preview is in progress"
        )}));
    };
    let read = async {
        let (left, right) = tokio::try_join!(
            async {
                decode(a, &pair.settings, &cache, left, true)
                    .await
                    .ok_or(())
            },
            async {
                decode(b, &pair.settings, &cache, right, false)
                    .await
                    .ok_or(())
            }
        )
        .ok()?;
        let mut left = left;
        let hints = CueHints {
            reference: Reference::pair(a, b),
            intro: b["mix_intro"].as_f64().unwrap_or_default(),
            outro: a["mix_outro"].as_f64().unwrap_or_default(),
            incoming_seconds: right
                .source
                .expected
                .max(pcm_time(right.pcm.buffered_head().len()).0),
        };
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            let tail = left.pcm.buffered_head();
            let head = right.pcm.buffered_head();
            let warm = prepared.filter(|_| {
                left.live_gain.is_none()
                    && right.live_gain.is_none()
                    && left.source.local.is_some()
                    && right.source.local.is_some()
            });
            let plan = warm
                .and_then(|p| p.for_click(tail, head, left.source.expected, hints.incoming_seconds))
                .or_else(|| {
                    render_preview(
                        tail,
                        head,
                        left.source.expected,
                        hints,
                        [left.live_gain.as_ref(), right.live_gain.as_ref()],
                    )
                })?;
            let cut = plan.info["join"].as_f64()? - plan.info["before"].as_f64()?;
            let skip = pcm_bytes((cut - left.seek).max(0.));
            if skip >= left.pcm.buffered_head().len() {
                return None;
            }
            left.seek += left.pcm.discard_intro(skip);
            Some(Ready {
                sources: [left, right],
                plan,
            })
        })
        .await
        .ok()?
    };
    tokio::select! {
        biased;
        _ = newer.changed() => Json(json!({"ok":false, "cancelled":true})),
        result = tokio::time::timeout(Duration::from_secs(30), read) => match result {
            Ok(Some(ready)) => commit(ready),
            _ => error(i18n::text(
                "Не удалось подготовить переход. Повторите позже",
                "Could not prepare this transition. Try again later",
            )),
        }
    }
}
