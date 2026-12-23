//! Choose the overlap by auditioning the measured levels, without
//! synthesizing audio or deriving a compressor from individual hits.
use super::super::blend::{Blend, Style};
use super::{HOP, RATE, decline, progress, rms};

pub(super) struct Envelope {
    pub bias: f32,
    pub release: f32,
    pub rise: f32,
    enter: f32,
    leave: f32,
}

impl Envelope {
    pub(super) fn new(outgoing: &[f32], incoming: &[f32]) -> Self {
        let (a, b) = (rms(outgoing), rms(incoming));
        let release = decline(outgoing, false);
        let rise = decline(incoming, true);
        let bias =
            (0.13 * (a - b) / (a + b).max(1.) + 0.18 * release - 0.06 * rise).clamp(-0.15, 0.15);
        // Measure each side over half the transition so individual kicks
        // cannot pump the gain. Correct only the excess above a 6 dB gap.
        let trim = |loud: &[f32], quiet: &[f32]| {
            (2. * rms(quiet).max(1.) / rms(loud).max(1.)).clamp(0.1, 1.)
        };
        let (old_start, old_end) = outgoing.split_at(outgoing.len() / 2);
        let (new_start, new_end) = incoming.split_at(incoming.len() / 2);
        Self {
            bias,
            release,
            rise,
            enter: trim(new_start, old_start),
            leave: trim(old_end, new_end),
        }
    }

    // With no kicks to separate, a narrow bass swap can undo a gradual
    // level change. Widen it without moving either end past the blend.
    pub(super) fn bass_width(&self, pivot: f32) -> f32 {
        (0.4 / self.enter.min(self.leave)).min(2. * pivot.min(1. - pivot))
    }

    pub(super) fn gains(&self, t: f32, blend: Option<&Blend>) -> (f32, f32) {
        let (input, output) = match blend {
            // Overlap already reserves headroom for the quiet entrance.
            // A second trim would pull down the ending before the swap.
            Some(b) if matches!(b.style, Style::Overlap | Style::Lead { .. } | Style::Phrase) => {
                return b.gains(t);
            }
            Some(blend) => blend.gains(t),
            None => self.smooth(t),
        };
        // Interpolate attenuation in dB across the entire overlap.
        // Only the louder side is reduced, never boost a quiet passage.
        let u = t * t * (3. - 2. * t);
        (input * self.enter.powf(1. - u), output * self.leave.powf(u))
    }

    fn smooth(&self, t: f32) -> (f32, f32) {
        let v = progress(t);
        let phase = (v + 4. * self.bias * v * (1. - v)) * std::f32::consts::FRAC_PI_2;
        let (input, output) = phase.sin_cos();
        // Let the partner fill space left by a natural fade or swell.
        (
            input + (1. - input) * self.release * t * (2. - t),
            output.max(0.) + (1. - output) * self.rise * (1. - t * t),
        )
    }
}

// Require a sustained 5–12 dB difference. Reject noise, a dying ending
// and an abrupt entrance anywhere in the proposed long overlap.
pub(super) fn steady_gap(tail: &[f32], head: &[f32]) -> bool {
    if tail.len().min(head.len()) < 100 {
        return false;
    }
    let (a, b) = (rms(tail), rms(head));
    b >= 180.
        && (0.25..=0.56).contains(&(b / a.max(1.)))
        && [(tail, a), (head, b)].into_iter().all(|(signal, level)| {
            signal
                .windows(100)
                .step_by(50)
                .chain([&signal[signal.len() - 100..]])
                .all(|window| (0.7..=1.4).contains(&(rms(window) / level)))
        })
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
            let (input, output) = envelope.gains(t, None);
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

#[test]
fn extended_overlap_rejects_noise_jumps_and_dying_tails() {
    let mut tail = [3000.; 800];
    let mut intro = [1200.; 800];
    assert!(steady_gap(&tail, &intro));
    assert!(!steady_gap(&tail, &tail));
    assert!(!steady_gap(&[300.; 800], &[120.; 800]));
    intro[700..].fill(2700.);
    assert!(!steady_gap(&tail, &intro));
    intro.fill(1200.);
    tail[700..].fill(300.);
    assert!(!steady_gap(&tail, &intro));
}
