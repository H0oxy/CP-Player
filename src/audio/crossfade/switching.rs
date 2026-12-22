//! Unanalysed handoffs for viewer requests and other automatic transitions.
use super::*;

#[derive(Clone, Copy, Default)]
pub(in crate::audio) struct Edges {
    attack: u64,
    release: u64,
    end: u64,
}

impl Edges {
    pub(in crate::audio) fn apply(self, frame: [i16; 2], at: u64) -> [i16; 2] {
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
            || b.fade.as_ref().is_some_and(|f| !f.done())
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
        let plan = Plan::plain(count)?;
        let mut pcm = std::mem::take(&mut b.pcm);
        pcm.truncate(count * FRAME);
        Some(Fade {
            pcm,
            gain: b.live_gain.take(),
            index: 0,
            advance: 0,
            frames: count,
            curve: plan.curve,
            sweep: None,
            low: [[0.; 2]; 2],
            limit: 1.,
        })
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
        if b.edges.release > b.edges.end.saturating_sub(b.frames) {
            return false;
        }
        b.edges.release = 0;
        true
    }

    pub(crate) fn soften_end(&self, ms: u64) {
        let mut b = self.buffers.lock();
        let pending = (b.pcm.len() / FRAME) as u64;
        let end = b.frames + pending;
        if b.edges.end == end && b.edges.release > 0 {
            return;
        }
        // Preserve the middle of short clips.
        b.edges.attack = b.edges.attack.min(end / 3);
        b.edges.release = (frames(ms) / 2).min(pending).min(end / 3);
        b.edges.end = end;
    }
}
