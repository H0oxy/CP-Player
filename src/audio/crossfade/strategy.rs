//! Choose processing once, outside the audio callbacks. The waveform
//! analyzer owns timing. No decision here changes the source clocks.
use super::{FRAME, Plan, RATE, effects};
use measure::{Energy, Passage, STEP, ratio};

mod ambience;
mod equalizer;
mod measure;
mod preflight;
mod repeat;
#[cfg(test)]
mod tests;
mod volume;
pub(super) use preflight::{
    audition, prefer_entry, prefer_exit, prefer_pickup, prefer_reference, refine,
};

#[derive(Clone, Default)]
pub(super) struct Processing {
    pub treble: Option<equalizer::Treble>,
    pub effect: Option<Box<effects::Processor>>,
}

impl Processing {
    pub(super) fn active(&self) -> bool {
        self.treble.is_some() || self.effect.is_some()
    }
}

fn smooth(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

pub(super) fn arrange(plan: &mut Plan, tail: &[u8], head: &[u8]) {
    if plan.info["style"] == "lead" {
        // The lead curve already has a measured attack, low-end
        // handoff and release. Keep all delayed audio out of the voice.
        plan.info["volume_mode"] = "lead".into();
        plan.info["eq_mode"] = "lead".into();
        return;
    }
    if plan.frames < RATE {
        return;
    }
    let start = tail.len() - plan.target() * FRAME;
    let end = tail.len() - plan.trailing * FRAME;
    let pcm = match &mut plan.retimed {
        Some((_, bytes)) => bytes.make_contiguous(),
        None => &tail[start..end],
    };
    let a = Passage::new(pcm);
    let b = Passage::new(&head[plan.leading * FRAME..][..plan.frames * FRAME]);
    if matches!(plan.info["style"].as_str(), Some("drums" | "phrase")) {
        // The crossover and both halves are locked to the beat pattern.
        plan.info["volume_mode"] = plan.info["style"].clone();
        equalizer::choose(plan, &a, &b);
        return;
    }
    if a.first.power().min(b.last.power()) < 80. * 80. {
        return;
    }
    let a = if repeat::fill(plan, tail, &a, &b).is_some() {
        Passage::new(plan.retimed.as_mut().unwrap().1.make_contiguous())
    } else {
        ambience::apply(plan, &a, &b);
        a
    };
    volume::choose(plan, &a, &b);
    equalizer::choose(plan, &a, &b);
}
