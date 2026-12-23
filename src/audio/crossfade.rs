//! The next song takes over at the first mixed frame. Keep the existing
//! hardware callbacks and the outgoing PCM, but start fresh source clocks.
use super::*;

mod analysis;
mod blend;
mod dynamics;
mod effects;
mod ending;
pub(crate) use ending::{CueHints, estimate_ending};
#[cfg(test)]
mod generalization;
#[cfg(test)]
mod musical;
mod prepared;
pub(crate) use prepared::PreparedPair;
mod preview_pair;
mod reference;
pub(crate) use preview_pair::render_preview;
pub(crate) use reference::Reference;
#[cfg(test)]
mod render_pair;
mod strategy;
mod stretch;
mod switching;
pub(crate) use analysis::{Plan, bpm, preview};
pub(super) use switching::Edges;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod timing;

pub(crate) const MAX_SECONDS: u32 = 12;
pub(crate) const TAIL_SECONDS: f64 = 28.;
pub(crate) const HEAD_SECONDS: f64 = 20.;

pub(crate) fn head_bytes(seconds: f64) -> usize {
    ((seconds.min(TAIL_SECONDS) + 1.) * RATE as f64) as usize * FRAME
}

pub(crate) struct Parked {
    fade: Option<Fade>,
    edges: Edges,
}

impl Playback {
    pub(crate) fn decoded(&self) -> f64 {
        let b = self.buffers.lock();
        (b.frames + (b.pcm.len() / FRAME) as u64) as f64 / RATE as f64
    }

    // Pause stops FFmpeg. Keep the mix and the independent volume ramps.
    // The incoming source reopens at the same frame through the normal seek.
    pub(crate) fn park(&self) -> (f64, Parked) {
        let mut b = self.buffers.lock();
        let frames = if b.stream_required {
            b.stream_position
        } else {
            b.frames
        };
        let fade = b.fade.take_if(|f| !f.done());
        let edges = b.edges.advanced(frames);
        b.pcm.clear();
        (frames as f64 / RATE as f64, Parked { fade, edges })
    }

    pub(crate) fn resume_fade(&self, parked: Parked) {
        let mut b = self.buffers.lock();
        b.fade = parked.fade;
        b.edges = parked.edges;
    }

    #[cfg(test)]
    pub(crate) fn crossfade_active(&self) -> bool {
        self.buffers.lock().fade.as_ref().is_some_and(|f| !f.done())
    }

    pub(crate) fn reserve_tail(&self, seconds: f64) {
        let mut b = self.buffers.lock();
        // A cached recording can have up to 48 seconds of runout in
        // addition to the overlap and the standby decoder's head start.
        b.limit = CAPACITY.max(((seconds.min(66.) + 1.) * RATE as f64) as usize * FRAME);
        let extra = b.limit.saturating_sub(b.pcm.len());
        b.pcm.reserve_exact(extra);
    }

    pub(crate) async fn plan_fade(
        &self,
        head: &[u8],
        seconds: f64,
        smart: bool,
        incoming: Option<&LiveGain>,
        hints: CueHints,
        prepared: Option<Arc<PreparedPair>>,
    ) -> Option<Plan> {
        let max = (seconds.min(f64::from(MAX_SECONDS)) * RATE as f64) as usize;
        let (tail, length, outgoing) = {
            let b = self.buffers.lock();
            if b.stream_required || !b.pcm.len().is_multiple_of(FRAME) {
                return None;
            }
            let mut tail = Vec::with_capacity(b.pcm.len());
            let (a, c) = b.pcm.as_slices();
            tail.extend_from_slice(a);
            tail.extend_from_slice(c);
            let level = b.live_gain.as_ref().map(|g| g.0.lock().clone());
            (tail, b.frames as usize + b.pcm.len() / FRAME, level)
        };
        let head = head.to_vec();
        let incoming = incoming.map(|g| g.0.lock().clone());
        let plan = tokio::task::spawn_blocking(move || {
            // The live normalizer depends on all audio heard so far.
            // Only reuse a fixed-gain pair on the matching stereo samples.
            if smart
                && outgoing.is_none()
                && incoming.is_none()
                && let Some(prepared) = prepared
                && let Some(plan) = prepared.reuse(&tail, &head, max, length)
            {
                return Some(plan);
            }
            Plan::prepare(
                &tail,
                &head,
                max,
                length,
                smart,
                hints,
                (outgoing, incoming),
            )
        })
        .await
        .ok()??;
        self.wait_fade(plan.target()).await;
        Some(plan)
    }

    pub(crate) async fn wait_fade(&self, target: usize) {
        // Let normal output and error handling continue during this wait.
        // Recompute from the device cursor after each wake, never wall time.
        loop {
            let frames = self.buffers.lock().pcm.len() / FRAME;
            if frames <= target {
                return;
            }
            time::sleep(Duration::from_secs_f64(
                (frames - target) as f64 / RATE as f64,
            ))
            .await;
        }
    }
}

impl Output {
    pub(crate) fn transition(
        &mut self,
        next: Playback,
        plan: &mut Plan,
        head: Vec<u8>,
    ) -> Option<(usize, f64)> {
        let devices = self.devices.as_ref()?;
        let mut result = None;
        let swapped = devices.transition(&self.playback, &next, |old, new| {
            result = plan.transfer(old, new, head.into());
            result.is_some()
        });
        if !swapped {
            return None;
        }
        self.playback = next;
        result
    }
}

impl Plan {
    fn prepare(
        tail: &[u8],
        head: &[u8],
        max: usize,
        length: usize,
        smart: bool,
        hints: CueHints,
        levels: (
            Option<super::normalize::Level>,
            Option<super::normalize::Level>,
        ),
    ) -> Option<Self> {
        let mut plan = Self::entry(tail, head, max, length, smart, hints, levels.clone())?;
        if smart {
            if max >= 4 * RATE
                && plan.info["simple"] != true
                && plan.info.get("vocal_after").is_none()
                && plan.info.get("musical_entry").is_none()
                && plan.info.get("loop_beats").is_none()
                && plan.info["volume_mode"] != "carry"
                && !matches!(plan.info["style"].as_str(), Some("drums" | "phrase"))
                && plan.target() + 2 * RATE < tail.len() / FRAME
                && let Some(cut) = analysis::release::propose(tail, plan.trailing)
                && cut < length
                && let Some(mut other) = Self::window(
                    &tail[..tail.len() - cut * FRAME],
                    head,
                    max,
                    length - cut,
                    ending::Mode::BeforeFade,
                    CueHints { outro: 0., ..hints },
                    levels.clone(),
                )
                && other.trailing <= RATE / 4
            {
                other.trailing += cut;
                other.info["outro"] = (other.trailing as f64 / RATE as f64).into();
                if strategy::prefer_exit(&plan, &other, tail, head, &levels) {
                    other.info["rhythmic_exit"] = true.into();
                    plan = other;
                }
            }
            if let Some(candidates) =
                analysis::pickup::propose(&plan, tail, head, max, hints.incoming_seconds)
            {
                let arranged = candidates.into_iter().filter_map(|mut p| {
                    if p.source_frames() > length.saturating_sub(p.trailing) / 3 {
                        return None;
                    }
                    strategy::arrange(&mut p, tail, head);
                    dynamics::adapt(&mut p, tail, head, levels.0.clone(), levels.1.clone());
                    Some(p)
                });
                if let Some(other) = strategy::best_pickup(&plan, arranged, tail, head, &levels) {
                    plan = other;
                }
            }
            if let Some(reference) = hints.reference {
                let candidate = reference
                    .candidate(tail, head, max, hints.incoming_seconds, &levels)
                    .filter(|p| p.source_frames() <= length.saturating_sub(p.trailing) / 3);
                reference.select(&mut plan, candidate, tail, head, &levels);
            }
            strategy::audition(&mut plan, tail, head, &levels);
        }
        plan.record_envelope();
        Some(plan)
    }

    fn entry(
        tail: &[u8],
        head: &[u8],
        max: usize,
        length: usize,
        smart: bool,
        hints: CueHints,
        levels: (
            Option<super::normalize::Level>,
            Option<super::normalize::Level>,
        ),
    ) -> Option<Self> {
        let mode = if smart {
            ending::Mode::Smart
        } else {
            ending::Mode::Ordinary
        };
        let initial = Self::window(tail, head, max, length, mode, hints, levels.clone())?;
        if !smart
            || max < 4 * RATE
            || initial.leading > RATE / 2
            || initial.info["matched"] == true
            || initial.info["simple"] == true
            || initial.info.get("vocal_after").is_some()
            || initial.target() + RATE > tail.len() / FRAME
        {
            return Some(initial);
        }
        let Some(skip) = analysis::entrance::propose(head, hints.intro) else {
            return Some(initial);
        };
        let remaining = (hints.incoming_seconds * RATE as f64) as usize;
        let budget = max.min(remaining.saturating_sub(skip) / 3);
        if budget < 4 * RATE {
            return Some(initial);
        }
        let later = CueHints {
            intro: 0.,
            incoming_seconds: (remaining - skip) as f64 / RATE as f64,
            ..hints
        };
        let Some(mut other) = Self::window(
            tail,
            &head[skip * FRAME..],
            budget,
            length,
            mode,
            later,
            levels.clone(),
        ) else {
            return Some(initial);
        };
        // A musical entry must not chain another cut or erase a return
        // in the first recording. Compare the rendered stereo levels.
        if other.leading > RATE / 5
            || other.trailing > initial.trailing
            || other.frames < 3 * RATE
            || other.target() + RATE > tail.len() / FRAME
        {
            return Some(initial);
        }
        other.leading += skip;
        other.info["intro"] = other.offset().into();
        if strategy::prefer_entry(&initial, &other, tail, head, &levels, hints.intro == 0.) {
            other.info["musical_entry"] = true.into();
            return Some(other);
        }
        Some(initial)
    }

    fn window(
        tail: &[u8],
        head: &[u8],
        max: usize,
        length: usize,
        mode: ending::Mode,
        hints: CueHints,
        levels: (
            Option<super::normalize::Level>,
            Option<super::normalize::Level>,
        ),
    ) -> Option<Self> {
        let smart = !matches!(mode, ending::Mode::Ordinary);
        let candidate = |limit, mode| {
            let mut plan = ending::plan(tail, head, limit, length, mode, hints)?;
            // A cached source already has its measured gain in the PCM.
            // For a cold source, check the release against the levels the
            // two callbacks will actually hear. Keep the same entrance.
            if plan.info.get("vocal_after").is_some()
                && (levels.0.is_some() || levels.1.is_some())
                && plan.target() + RATE / 2 <= tail.len() / FRAME
            {
                let old = levels
                    .0
                    .clone()
                    .map(|g| dynamics::project_lead(tail, g, None));
                let new = levels
                    .1
                    .clone()
                    .map(|g| dynamics::project_lead(head, g, Some(&plan)));
                if let Some(heard) = ending::plan(
                    old.as_deref().unwrap_or(tail),
                    new.as_deref().unwrap_or(head),
                    limit,
                    length,
                    mode,
                    hints,
                ) && heard.leading == plan.leading
                    && heard.info["vocal_after"] == plan.info["vocal_after"]
                    && heard.target().abs_diff(plan.target()) <= RATE
                {
                    plan = heard;
                }
            }
            if smart && plan.info["simple"] != true {
                strategy::arrange(&mut plan, tail, head);
            }
            dynamics::adapt(&mut plan, tail, head, levels.0.clone(), levels.1.clone());
            Some(plan)
        };
        let mut plan = candidate(max, mode)?;
        if smart && plan.info["simple"] != true {
            plan = strategy::refine(plan, tail, head, max, &levels, candidate);
        }
        Some(plan)
    }

    // Both device callbacks are locked here. The old cursor may have moved
    // since plan_fade woke up or while the engine revalidated the queue.
    fn transfer(
        &mut self,
        old: &mut Buffers,
        new: &mut Buffers,
        mut head: VecDeque<u8>,
    ) -> Option<(usize, f64)> {
        let remaining = (old.pcm.len() / FRAME).checked_sub(self.trailing)?;
        let late = self.source_frames().checked_sub(remaining)?;
        let available = (head.len() / FRAME).checked_sub(self.leading)?;
        // A stretched tail starts with 40 ms of the exact source. Beyond
        // that we cannot splice into it without a jump in the waveform.
        let timed = self.sweep.is_some()
            || self.processing.active()
            || self.retimed.is_some()
            || self.info.get("balance_db").is_some()
            || self.info.get("contour_db").is_some();
        let stalled = late > RATE / 25 && timed;
        let frames = if stalled {
            remaining.min(available).min(self.frames)
        } else {
            self.frames.checked_sub(late)?
        };
        let minimum = if self.frames < RATE / 3 {
            RATE / 25
        } else {
            RATE / 4
        };
        if frames < minimum
            || frames > available
            || !old.pcm.len().is_multiple_of(FRAME)
            || old.stream_required
            || old.failure.is_some()
            || old.warning.is_some()
            || old.fade.as_ref().is_some_and(|f| !f.done())
            || old
                .live_gain
                .as_ref()
                .zip(new.live_gain.as_ref())
                .is_some_and(|(a, b)| Arc::ptr_eq(&a.0, &b.0))
        {
            return None;
        }
        if old.bridge.is_some() {
            new.bridge = Some(crate::bridge::Sender::open()?);
        }
        // Advance the incoming beat by exactly the rendered frame count.
        // Never sacrifice a long opening to compensate for a stalled task.
        if stalled {
            self.info["matched"] = false.into();
            if self.info.get("mix_reference").is_some() {
                self.info["mix_reference"] = "fallback".into();
            }
            self.info["bass"] = false.into();
            self.info["bias"] = 0.into();
            self.recovery = 0;
            for key in [
                "style",
                "tempo_ratio",
                "level_db",
                "recovery_seconds",
                "vocal_after",
                "tail_seconds",
                "volume_mode",
                "eq_mode",
                "filter_mode",
                "tone_match",
                "center_swap",
                "effect",
                "loop_beats",
                "contour_db",
                "balance_db",
                "separation_db",
                "rhythmic_exit",
                "musical_entry",
                "entry_section",
                "section_db",
                "pivot",
                "bass_width",
            ] {
                self.info.as_object_mut()?.remove(key);
            }
            self.sweep = None;
            self.processing = Default::default();
            self.retimed = None;
            self.curve = Self::plain(frames)?.curve;
            self.record_envelope();
        } else if late > 0
            && (self.info["matched"] == true
                || self.info.get("vocal_after").is_some()
                || self.processing.effect.is_some()
                || self.retimed.is_some())
        {
            // Align beats, vocal entrances and returns aimed at a gap.
            // A gain contour or filter alone must not skip the first
            // samples just because the audio callback ran first.
            if late <= RATE / 25 && self.frames <= available {
                self.leading += late;
                self.info["intro"] = self.offset().into();
                if let Some(at) = self.info["vocal_after"].as_f64() {
                    self.info["vocal_after"] = (at - late as f64 / RATE as f64).into();
                }
            } else {
                self.info["matched"] = false.into();
            }
        }
        if self.info.get("vocal_after").is_some()
            && let Some(live) = &new.live_gain
        {
            live.0.lock().protect_lead(frames);
        }
        head.drain(..self.leading * FRAME);
        new.broadcast_stream = old.broadcast_stream;
        new.reconnect_bridge = old.reconnect_bridge;
        new.mirror = old.mirror.take();
        new.limit = new.limit.max(head.len());
        new.pcm = head;
        let pcm = if let Some((_, mut stretched)) = self.retimed.take() {
            stretched.drain(..late * FRAME);
            stretched
        } else {
            std::mem::take(&mut old.pcm)
        };
        new.fade = Some(Fade {
            pcm,
            gain: old.live_gain.take(),
            edges: old.edges.advanced(old.frames),
            index: 0,
            advance: if timed && !stalled { late } else { 0 },
            frames,
            recovery: self.recovery,
            curve: std::mem::take(&mut self.curve),
            sweep: self.sweep.take(),
            processing: std::mem::take(&mut self.processing),
            low: [[0.; 2]; 2],
            limit: 1.,
        });
        Some((new.pcm.len(), frames as f64 / RATE as f64))
    }
}

pub(crate) struct Fade {
    pcm: VecDeque<u8>,
    gain: Option<LiveGain>,
    edges: Edges,
    index: usize,
    advance: usize,
    frames: usize,
    recovery: usize,
    curve: Vec<[f32; 4]>,
    sweep: Option<blend::Sweep>,
    processing: strategy::Processing,
    low: [[f32; 2]; 2],
    limit: f32,
}

impl Fade {
    pub(super) fn done(&self) -> bool {
        self.index >= self.frames + self.recovery
    }

    // One lock per device block. Neither the old decoder nor the playlist
    // can block the callback. Both mixes share the same stereo peak guard.
    pub(super) fn block(&mut self) -> impl FnMut([i16; 2]) -> [i16; 2] + '_ {
        self.observed(|_, _| {})
    }

    // Only the planner needs separated, processed tracks. The device
    // instantiation has an empty observer and no extra meter or buffer.
    fn observed<'a>(
        &'a mut self,
        mut observe: impl FnMut([f32; 2], [f32; 2]) + 'a,
    ) -> impl FnMut([i16; 2]) -> [i16; 2] + 'a {
        let Self {
            pcm,
            gain,
            edges,
            index,
            advance,
            frames,
            recovery,
            curve,
            sweep,
            processing,
            low,
            limit,
        } = self;
        let mut gain = gain.as_ref().map(|g| g.0.lock());
        let step = (curve.len() - 1) as f32 / (*frames + *advance - 1) as f32;
        let end_gain = curve.last().unwrap()[1];
        let mut guarded = |frame: [f32; 2]| {
            let peak = frame[0].abs().max(frame[1].abs());
            *limit = (*limit + 0.0004).min(1.).min(32767. / peak.max(1.));
            frame.map(|s| (s * *limit).round() as i16)
        };
        move |incoming| {
            if *index >= *frames - 1 {
                let elapsed = *index + 1 - *frames;
                if elapsed >= *recovery {
                    *index = *frames + *recovery;
                    return incoming;
                }
                *index += 1;
                let scale = 1. + (end_gain - 1.) * dynamics::remaining(elapsed, *recovery);
                return guarded(incoming.map(|v| f32::from(v) * scale));
            }
            let mut read =
                || i16::from_le_bytes([pcm.pop_front().unwrap(), pcm.pop_front().unwrap()]);
            let mut outgoing = [read(), read()];
            if let Some(level) = &mut gain {
                outgoing = level.apply(outgoing);
            }
            outgoing = edges.apply(outgoing, *index as u64);
            // Catch up within the first quarter second. Start on the
            // original gain and finish the bass swap on the planned beat.
            let catch_up = (*index as f32 / (RATE / 4) as f32).min(1.) * *advance as f32;
            let pos = (*index as f32 + catch_up) * step;
            let at = (pos as usize).min(curve.len() - 2);
            let frac = pos - at as f32;
            let [a, b, x, y] =
                std::array::from_fn(|i| curve[at][i] * (1. - frac) + curve[at + 1][i] * frac);
            let mut first = [0.; 2];
            let mut second = [0.; 2];
            for ch in 0..2 {
                let l = outgoing[ch] as f32;
                let r = incoming[ch] as f32;
                // 150 Hz single-pole splits, independent for each song.
                low[0][ch] += 0.021145 * (l - low[0][ch]);
                low[1][ch] += 0.021145 * (r - low[1][ch]);
                let mut pair = [a * l - x * low[0][ch], b * r - y * low[1][ch]];
                if let Some(band) = &mut processing.treble {
                    band.apply(&mut pair, [l, r], [a, b], ch, at, frac);
                }
                if let Some(filter) = sweep {
                    pair = filter.process(pair, ch, at, frac);
                }
                first[ch] = pair[0];
                second[ch] = pair[1];
            }
            if let Some(effect) = &mut processing.effect {
                first = effect.apply(first, *index + *advance);
            }
            observe(first, second);
            *index += 1;
            guarded([first[0] + second[0], first[1] + second[1]])
        }
    }
}
