//! Choose the overlap by auditioning the measured levels, without
//! synthesizing audio or deriving a compressor from individual hits.
use super::{HOP, RATE, decline, progress, rms};

pub(super) struct Envelope {
    pub bias: f32,
    pub release: f32,
    pub rise: f32,
}

impl Envelope {
    pub(super) fn new(outgoing: &[f32], incoming: &[f32]) -> Self {
        let (a, b) = (rms(outgoing), rms(incoming));
        let release = decline(outgoing, false);
        let rise = decline(incoming, true);
        let bias =
            (0.13 * (a - b) / (a + b).max(1.) + 0.18 * release - 0.06 * rise).clamp(-0.15, 0.15);
        Self {
            bias,
            release,
            rise,
        }
    }

    pub(super) fn gains(&self, t: f32) -> (f32, f32) {
        let v = progress(t);
        let phase = (v + 4. * self.bias * v * (1. - v)) * std::f32::consts::FRAC_PI_2;
        let (input, output) = phase.sin_cos();
        // Let the partner fill space left by a natural fade or swell.
        (
            input + (1. - input) * self.release * t * (2. - t),
            output + (1. - output) * self.rise * (1. - t * t),
        )
    }
}

pub(super) fn duration(tail: &[f32], head: &[f32], base: usize, max: usize) -> usize {
    if base < RATE || base + RATE / 2 > max {
        return base;
    }
    let mut best = (f32::INFINITY, base);
    for frames in (base..=max).step_by(RATE / 2) {
        let n = frames / HOP;
        let old = &tail[tail.len() - n..];
        let new = &head[..n];
        let envelope = Envelope::new(old, new);
        // Predict the mixed power in one-second windows, advancing by
        // half a second. Avoid a sudden jump or a hole between sections.
        let level = |i: usize| {
            let t = (i + 50) as f32 / n as f32;
            let (input, output) = envelope.gains(t);
            let power = (output * rms(&old[i..i + 100])).hypot(input * rms(&new[i..i + 100]));
            20. * power.max(1.).log10()
        };
        let first = level(0);
        let mut last = first;
        let mut jump = 0f32;
        let mut low = first;
        for i in (50..n - 100).step_by(50).chain([n - 100]) {
            let db = level(i);
            jump = jump.max((db - last).abs());
            low = low.min(db);
            last = db;
        }
        let dip = first.min(last) - low;
        // The number of kicks in a window can vary by one. Keep the
        // shorter handoff when that is all the level change we see.
        if frames == base && jump.max(dip) < 2.5 {
            return base;
        }
        let penalty = (frames - base) as f32 / RATE as f32 * 0.35;
        let score = jump + 0.5 * dip + penalty;
        if score < best.0 {
            best = (score, frames);
        }
    }
    best.1
}

#[test]
fn an_entrance_can_fill_a_dip_earlier_without_extending_a_steady_mix() {
    let mut tail = [1000.; 900];
    let head = [1000.; 900];
    let base = 5 * RATE;
    assert_eq!(duration(&tail, &head, base, 9 * RATE), base);
    tail[425..565].fill(110.);
    let chosen = duration(&tail, &head, base, 9 * RATE);
    assert!(chosen > base && chosen <= 9 * RATE);
    assert_eq!(duration(&tail, &head, base, base), base);
}
