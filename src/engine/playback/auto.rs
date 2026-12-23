//! An explicit playlist join uses the same clocks, devices and handoff as
//! a natural overlap. No queue item is consumed while the pair is opening.
use super::*;
use crate::audio::{LiveGain, crossfade::Plan};

pub(crate) struct AutoSource {
    pub source: Source,
    pub pcm: crate::media::Prepared,
    pub seek: f64,
    pub live_gain: Option<LiveGain>,
}

pub(in crate::engine) struct AutoMix {
    next: Entry,
    ready: Option<(Start, Plan)>,
    normalized: bool,
    proxy: String,
}

impl AutoSource {
    // Background analysis and an explicit click must decode the same window.
    pub(crate) async fn window(
        mut source: Source,
        outgoing: bool,
        live_gain: Option<LiveGain>,
    ) -> Option<Self> {
        use crate::{audio::pcm_time, media::check_duration};
        let expected = source.expected;
        // Two seconds of margin for rounded catalogue durations. Never
        // present a truncated download or an arbitrary middle as the end.
        let (seek, limit) = if outgoing {
            ((expected - 46.).max(0.), 48)
        } else {
            (0., 41)
        };
        let mut pcm = source.prepare(seek).await.ok()?;
        let bytes = pcm.mix_window(limit).await?;
        let (span, aligned) = pcm_time(bytes.len());
        if !aligned || span <= 0. {
            return None;
        }
        let duration = if outgoing {
            if span >= f64::from(limit) {
                return None;
            }
            check_duration(seek + span, expected).ok()?;
            seek + span
        } else {
            if expected > 0. {
                check_duration(span, expected.min(f64::from(limit))).ok()?;
            }
            if span < f64::from(limit) {
                span
            } else {
                expected
            }
        };
        source.expected = duration;
        Some(AutoSource {
            source,
            pcm,
            seek,
            live_gain,
        })
    }

    fn start(self, item: &mut Entry, settings: &Value) -> Option<Start> {
        let Source {
            track,
            local,
            expected,
            gain,
        } = self.source;
        policy(item, &track, expected, settings).ok()?;
        item.ready = Arc::new(OnceCell::new_with(Some(Ok(track.clone()))));
        Some(Start {
            capture: None,
            key: item.key(),
            track,
            pcm: self.pcm,
            continuation: None,
            expected,
            gain,
            live_gain: self.live_gain,
            local: local.is_some(),
            seek: self.seek,
        })
    }
}

impl Engine {
    pub(crate) fn pause_for_auto(&mut self) -> u64 {
        self.paused = true;
        let (played, fade) = self.playback.park();
        self.interrupt(self.position + played);
        self.playback.resume_fade(fade);
        self.generation
    }

    pub(crate) fn play_transition(
        &mut self,
        generation: u64,
        pid: &str,
        index: usize,
        sources: [AutoSource; 2],
        plan: Plan,
    ) -> Option<u64> {
        if self.generation != generation || !self.paused {
            return None;
        }
        let count = self.lib.get(pid)?.tracks.len();
        let mut a = self.playlist_entry(pid, index)?;
        let mut b = self.playlist_entry(pid, (index + 1) % count)?;
        let [left, right] = sources;
        let start = left.start(&mut a, &self.s)?;
        let incoming = right.start(&mut b, &self.s)?;
        let id = a.id;
        self.play_playlist_entry(a);
        self.position = start.seek;
        self.playback.soften_start(100, start.expected - start.seek);
        self.prepared = Some(start);
        self.auto_mix = Some(Box::new(AutoMix {
            next: b,
            ready: Some((incoming, plan)),
            normalized: self.s["normalize"] == true,
            proxy: self.proxy.clone(),
        }));
        Some(id)
    }

    // The pair is one explicit selection, even with other personal songs
    // queued. A priority request or a reordered playlist supersedes it.
    pub(super) fn auto_successor(&self) -> Option<&Entry> {
        let mix = self.auto_mix.as_ref()?;
        if mix.normalized != (self.s["normalize"] == true) || mix.proxy != self.proxy {
            return None;
        }
        let next = &mix.next;
        let Origin::Playlist(pid) = &next.origin else {
            return None;
        };
        let (p, i) = self.lib.peek()?;
        (p.id == *pid
            && p.smart_mix()
            && p.tracks[i]["url"] == next.url()
            && self.immediate().is_none())
        .then_some(next)
    }

    pub(super) fn auto_target(&self, next: &Entry) -> Option<usize> {
        let mix = self.auto_mix.as_ref()?;
        if next.id != mix.next.id {
            return None;
        }
        Some(mix.ready.as_ref()?.1.target())
    }

    pub(super) fn take_auto(&mut self, next: &Entry) -> Option<(Start, Plan)> {
        let mix = self.auto_mix.as_mut()?;
        (next.id == mix.next.id).then(|| mix.ready.take()).flatten()
    }

    pub(super) fn advance_mix(&mut self, next: Entry) {
        let selected = self.auto_successor().is_some_and(|item| item.id == next.id);
        self.finish(true);
        if selected {
            self.select_entry(next, 0.);
        } else {
            self.take_next();
        }
    }
}
