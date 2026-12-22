//! The next song takes over at the first mixed frame. Keep the existing
//! hardware callbacks and the outgoing PCM, but start fresh source clocks.
use super::*;

mod analysis;
mod blend;
#[cfg(test)]
mod generalization;
#[cfg(test)]
mod musical;
mod stretch;
mod switching;
pub(crate) use analysis::{Plan, bpm, tempo_distance};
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

impl Playback {
    // Pause stops FFmpeg. Preserve just the outgoing tail and filter state.
    // The incoming source reopens at the same frame through the normal seek.
    pub(crate) fn park(&self) -> (f64, Option<Fade>) {
        let mut b = self.buffers.lock();
        let frames = if b.stream_required {
            b.stream_position
        } else {
            b.frames
        };
        let fade = b.fade.take_if(|f| !f.done());
        if fade.is_some() {
            b.pcm.clear();
        }
        (frames as f64 / RATE as f64, fade)
    }

    pub(crate) fn resume_fade(&self, fade: Option<Fade>) {
        self.buffers.lock().fade = fade;
    }

    #[cfg(test)]
    pub(crate) fn crossfade_active(&self) -> bool {
        self.buffers.lock().fade.as_ref().is_some_and(|f| !f.done())
    }

    pub(crate) fn reserve_tail(&self, seconds: f64) {
        let mut b = self.buffers.lock();
        b.limit = CAPACITY.max(head_bytes(seconds));
        let extra = b.limit.saturating_sub(b.pcm.len());
        b.pcm.reserve_exact(extra);
    }

    pub(crate) async fn plan_fade(&self, head: &[u8], seconds: f64, smart: bool) -> Option<Plan> {
        let max = (seconds.min(f64::from(MAX_SECONDS)) * RATE as f64) as usize;
        let mut plan = if !smart {
            let b = self.buffers.lock();
            if b.stream_required || !b.pcm.len().is_multiple_of(FRAME) {
                return None;
            }
            Plan::plain(max.min(b.pcm.len() / FRAME).min(head.len() / FRAME))?
        } else {
            let tail = {
                let b = self.buffers.lock();
                if b.stream_required
                    || b.pcm.len() < RATE * FRAME / 3
                    || !b.pcm.len().is_multiple_of(FRAME)
                {
                    return None;
                }
                let len = b.pcm.len().min(head_bytes(seconds));
                let mut bytes = Vec::with_capacity(len);
                let (a, b) = b.pcm.as_slices();
                let from_b = b.len().min(len);
                bytes.extend_from_slice(&a[a.len() - (len - from_b)..]);
                bytes.extend_from_slice(&b[b.len() - from_b..]);
                bytes
            };
            // Tempo correction is bounded to the outgoing tail. Keep both
            // device callbacks and manual Next available while it runs.
            let head = head.to_vec();
            tokio::task::spawn_blocking(move || Plan::new(&tail, &head, max))
                .await
                .ok()??
        };
        plan.record_envelope();
        // Let normal output and error handling continue during this wait.
        // Recompute from the device cursor after each wake, never wall time.
        loop {
            let frames = self.buffers.lock().pcm.len() / FRAME;
            if frames <= plan.target() {
                return Some(plan);
            }
            time::sleep(Duration::from_secs_f64(
                (frames - plan.target()) as f64 / RATE as f64,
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
        let stalled = late > RATE / 25 && (self.retimed.is_some() || self.sweep.is_some());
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
            self.info["bass"] = false.into();
            self.info["bias"] = 0.into();
            for key in ["style", "tempo_ratio"] {
                self.info.as_object_mut()?.remove(key);
            }
            self.sweep = None;
            self.retimed = None;
            self.curve = Self::plain(frames)?.curve;
            self.record_envelope();
        } else if late > 0 && (self.info["matched"] == true || self.sweep.is_some()) {
            if late <= RATE / 25 && self.frames <= available {
                self.leading += late;
                self.info["intro"] = self.offset().into();
            } else {
                self.info["matched"] = false.into();
            }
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
            index: 0,
            advance: if self.sweep.is_some() { late } else { 0 },
            frames,
            curve: std::mem::take(&mut self.curve),
            sweep: self.sweep.take(),
            low: [[0.; 2]; 2],
            limit: 1.,
        });
        Some((new.pcm.len(), frames as f64 / RATE as f64))
    }
}

pub(crate) struct Fade {
    pcm: VecDeque<u8>,
    gain: Option<LiveGain>,
    index: usize,
    advance: usize,
    frames: usize,
    curve: Vec<[f32; 4]>,
    sweep: Option<blend::Sweep>,
    low: [[f32; 2]; 2],
    limit: f32,
}

impl Fade {
    pub(super) fn done(&self) -> bool {
        self.index >= self.frames
    }

    // One lock per device block. Neither the old decoder nor the playlist
    // can block the callback. Both mixes share the same stereo peak guard.
    pub(super) fn block(&mut self) -> impl FnMut([i16; 2]) -> [i16; 2] + '_ {
        let Self {
            pcm,
            gain,
            index,
            advance,
            frames,
            curve,
            sweep,
            low,
            limit,
        } = self;
        let mut gain = gain.as_ref().map(|g| g.0.lock());
        let step = (curve.len() - 1) as f32 / (*frames + *advance - 1) as f32;
        move |incoming| {
            if *index >= *frames - 1 {
                *index = *frames;
                return incoming;
            }
            let mut read =
                || i16::from_le_bytes([pcm.pop_front().unwrap(), pcm.pop_front().unwrap()]);
            let mut outgoing = [read(), read()];
            if let Some(level) = &mut gain {
                outgoing = level.apply(outgoing);
            }
            // Catch up within the first quarter second. Start on the
            // original gain and finish the bass swap on the planned beat.
            let catch_up = (*index as f32 / (RATE / 4) as f32).min(1.) * *advance as f32;
            let pos = (*index as f32 + catch_up) * step;
            let at = (pos as usize).min(curve.len() - 2);
            let frac = pos - at as f32;
            let [a, b, x, y] =
                std::array::from_fn(|i| curve[at][i] * (1. - frac) + curve[at + 1][i] * frac);
            *index += 1;
            let frame: [f32; 2] = std::array::from_fn(|ch| {
                let l = outgoing[ch] as f32;
                let r = incoming[ch] as f32;
                // 150 Hz single-pole splits, independent for each song.
                low[0][ch] += 0.021145 * (l - low[0][ch]);
                low[1][ch] += 0.021145 * (r - low[1][ch]);
                let pair = [a * l - x * low[0][ch], b * r - y * low[1][ch]];
                match sweep {
                    Some(filter) => filter.mix(pair, ch, at, frac),
                    None => pair[0] + pair[1],
                }
            });
            let peak = frame[0].abs().max(frame[1].abs());
            *limit = (*limit + 0.0004).min(1.).min(32767. / peak.max(1.));
            frame.map(|s| (s * *limit).round() as i16)
        }
    }
}
