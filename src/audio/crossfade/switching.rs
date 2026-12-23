//! Unanalysed handoffs for viewer requests and other automatic transitions.
use super::*;

#[derive(Clone, Copy, Default)]
pub(in crate::audio) struct Edges {
    offset: u64,
    attack: u64,
    release: u64,
    end: u64,
}

impl Edges {
    pub(super) fn advanced(mut self, frames: u64) -> Self {
        self.offset += frames;
        self
    }

    pub(in crate::audio) fn apply(self, frame: [i16; 2], at: u64) -> [i16; 2] {
        let at = at + self.offset;
        let left = self.end.saturating_sub(at + 1);
        let t = if at < self.attack {
            at as f32 / self.attack as f32
        } else if left < self.release {
            left as f32 / self.release as f32
        } else {
            return frame;
        };
        scale(frame, t * t * (3. - 2. * t))
    }
}

fn frames(ms: u64) -> u64 {
    ms.min(5000) * RATE as u64 / 1000
}

impl Playback {
    #[cfg(test)]
    pub(crate) fn has_attack(&self) -> bool {
        self.buffers.lock().edges.attack > 0
    }

    // A priority request can interrupt a personal track before its natural
    // end. Transfer queued frames only after the new decoder is ready.
    pub(crate) fn priority_fade(
        &self,
        ms: u64,
        duration: f64,
        incoming: Option<&LiveGain>,
    ) -> Option<Fade> {
        if ms == 0 || !self.live() {
            return None;
        }
        let mut b = self.buffers.lock();
        if b.stream_required
            || b.failure.is_some()
            || b.warning.is_some()
            || b.live_gain
                .as_ref()
                .zip(incoming)
                .is_some_and(|(a, b)| Arc::ptr_eq(&a.0, &b.0))
        {
            return None;
        }
        let mut count = (b.pcm.len() / FRAME).min(frames(ms) as usize);
        if duration > 0. {
            count = count.min((duration * RATE as f64 / 3.) as usize);
        }
        let mixing = b.fade.as_ref().is_some_and(|f| !f.done());
        if mixing {
            count = count.min(RATE * 15 / 100);
        }
        let plan = Plan::plain(count)?;
        let mut pcm = std::mem::take(&mut b.pcm);
        pcm.truncate(count * FRAME);
        let mut gain = b.live_gain.take();
        // Freeze at most 150 ms of the actual mix. Do this before ducking
        // and volume, with no third decoder or nested mixer in the callback.
        if mixing {
            let live = gain.take();
            let mut level = live.as_ref().map(|g| g.0.lock());
            let mut blend = b.fade.as_mut().unwrap().block();
            for frame in pcm.make_contiguous().as_chunks_mut::<FRAME>().0 {
                let raw = [
                    i16::from_le_bytes([frame[0], frame[1]]),
                    i16::from_le_bytes([frame[2], frame[3]]),
                ];
                let input = level.as_mut().map_or(raw, |l| l.apply(raw));
                let [left, right] = blend(input);
                frame[..2].copy_from_slice(&left.to_le_bytes());
                frame[2..].copy_from_slice(&right.to_le_bytes());
            }
        }
        Some(Fade {
            pcm,
            gain,
            edges: b.edges.advanced(b.frames),
            index: 0,
            advance: 0,
            frames: count,
            recovery: 0,
            curve: plan.curve,
            sweep: None,
            processing: Default::default(),
            low: [[0.; 2]; 2],
            limit: 1.,
        })
    }

    pub(crate) fn start_priority(&self, fade: Option<Fade>) {
        self.buffers.lock().fade = fade;
    }

    pub(crate) fn soften_start(&self, ms: u64, duration: f64) {
        let attack = frames(ms) / 2;
        self.buffers.lock().edges.attack = if duration > 0. {
            attack.min((duration * RATE as f64 / 3.) as u64)
        } else {
            attack
        };
    }

    pub(crate) fn has_release(&self) -> bool {
        self.buffers.lock().edges.release > 0
    }

    // A cold decoder can take the entire tail to open. Arm a normal release
    // first. Never jump back to full volume once the audience has heard it.
    pub(crate) fn can_overlap(&self) -> bool {
        let mut b = self.buffers.lock();
        if b.edges.release > b.edges.end.saturating_sub(b.frames + b.edges.offset) {
            return false;
        }
        b.edges.release = 0;
        true
    }

    pub(crate) fn soften_end(&self, ms: u64) {
        let mut b = self.buffers.lock();
        let pending = (b.pcm.len() / FRAME) as u64;
        let at = b.frames + b.edges.offset;
        let end = at + pending;
        if b.edges.release > 0
            && (b.edges.end == end || b.edges.end.saturating_sub(at) < b.edges.release)
        {
            return;
        }
        // Preserve the middle of short clips.
        b.edges.attack = b.edges.attack.min(end / 3);
        b.edges.release = (frames(ms) / 2).min(pending).min(end / 3);
        b.edges.end = end;
    }
}
