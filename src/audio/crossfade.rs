//! The next song takes over at the first mixed frame. Keep the existing
//! hardware callbacks and the outgoing PCM, but start fresh source clocks.
use super::*;

mod analysis;
mod switching;
pub(crate) use analysis::{Plan, bpm, tempo_distance};
pub(super) use switching::Edges;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod timing;

pub(crate) fn head_bytes(seconds: f64) -> usize {
    ((seconds.min(13.) + 1.) * RATE as f64) as usize * FRAME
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

    pub(crate) async fn plan_fade(
        &self,
        head: &[u8],
        seconds: f64,
        settings: &serde_json::Value,
    ) -> Option<Plan> {
        let simple = settings["crossfade_seconds"] == 0;
        let max = (seconds * RATE as f64) as usize;
        let plan = if simple {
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
                let mut bytes = Vec::with_capacity(b.pcm.len());
                let (a, b) = b.pcm.as_slices();
                bytes.extend_from_slice(a);
                bytes.extend_from_slice(b);
                bytes
            };
            Plan::new(&tail, head, max, settings)?
        };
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
        let frames = (old.pcm.len() / FRAME).checked_sub(self.trailing)?;
        let late = self.frames.checked_sub(frames)?;
        let available = (head.len() / FRAME).checked_sub(self.leading)?;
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
        if late > 0 && self.info["matched"] == true {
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
        new.fade = Some(Fade {
            pcm: std::mem::take(&mut old.pcm),
            gain: old.live_gain.take(),
            index: 0,
            frames,
            curve: std::mem::take(&mut self.curve),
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
    frames: usize,
    curve: Vec<[f32; 4]>,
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
            frames,
            curve,
            low,
            limit,
        } = self;
        let mut gain = gain.as_ref().map(|g| g.0.lock());
        let step = (curve.len() - 1) as f32 / (*frames - 1) as f32;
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
            let pos = *index as f32 * step;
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
                a * l + b * r - x * low[0][ch] - y * low[1][ch]
            });
            let peak = frame[0].abs().max(frame[1].abs());
            *limit = (*limit + 0.0004).min(1.).min(32767. / peak.max(1.));
            frame.map(|s| (s * *limit).round() as i16)
        }
    }
}
