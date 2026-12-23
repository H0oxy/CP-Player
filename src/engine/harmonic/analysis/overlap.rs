//! Simulate short, centred and late handoffs with quantized powers.
//! No PCM, allocation, or tempo search in the playlist's pair loop.
use super::preview::{Shape, Window};

// Count disagreement at occupied time slots only. A silent or sparse
// band provides no evidence for or against alignment.
fn mismatch(x: u16, y: u16) -> f32 {
    if x.count_ones().min(y.count_ones()) < 3 {
        return 0.;
    }
    (x ^ y).count_ones() as f32 / (x | y).count_ones() as f32
}

fn estimate(a: &Window, b: &Window) -> f32 {
    let rhythm =
        0.75 * mismatch(a.accents[0], b.accents[0]) + 0.45 * mismatch(a.accents[1], b.accents[1]);
    let colour = f32::from(
        a.brightness
            .abs_diff(b.brightness)
            .saturating_sub(3)
            .min(10),
    ) * 0.06;
    let left = a.rms.map(|v| f32::from(v).powi(2));
    let right = b.rms.map(|v| f32::from(v).powi(2));
    let bass = |v: u8| f32::from(v.min(100)) * 0.01;
    let low_a = a.bass.map(bass);
    let low_b = b.bass.map(bass);
    let reference = ((left[0] + right[3]) * 0.5).max(1.);
    let mut best = f32::INFINITY;
    // Incoming power at each quarter midpoint and first quarter with
    // incoming bass. Pass the bass once. The removed bass can expose a
    // dip even when full-band levels at the two ends are identical.
    for (weight, swap) in [
        ([0.15, 0.70, 0.95, 1.], 1),
        ([0.04, 0.31, 0.69, 0.96], 2),
        ([0., 0.05, 0.30, 0.85], 3),
    ] {
        let mut previous = left[0];
        let mut step = 0f32;
        let mut floor = reference;
        for i in 0..4 {
            let from = left[i] * (1. - low_a[i / 2]);
            let to = right[i] * (1. - low_b[i / 2]);
            let low = if i < swap {
                left[i] * low_a[i / 2]
            } else {
                right[i] * low_b[i / 2]
            };
            let power = from * (1. - weight[i]) + to * weight[i] + low;
            floor = floor.min(power);
            step = step.max((power - previous).abs());
            previous = power;
        }
        let abrupt = step.max((right[3] - previous).abs()) / reference;
        let hole = (0.5 - floor / reference).max(0.);
        best = best.min((abrupt - 0.35).clamp(0., 2.) * 0.55 + 1.4 * hole);
    }
    rhythm + colour + best
}

pub(super) fn penalty(a: &Shape, b: &Shape, bpm: Option<(u32, u32)>) -> f32 {
    let Some((x, y)) = bpm else {
        return 0.;
    };
    // Octave fits still use the separate 8 vs 16 beat estimate. Here
    // both contours must have the same number of beats at a direct tempo.
    if !a.steady || !b.steady || x.max(y) * 100 > 108 * x.min(y) {
        return 0.;
    }
    let (Some(left), Some(right)) = (&a.windows, &b.windows) else {
        return 0.;
    };
    let mut best = f32::INFINITY;
    let mut short = None;
    for (x, y) in left.iter().zip(right) {
        if let (Some(x), Some(y)) = (x, y) {
            let risk = estimate(x, y);
            short.get_or_insert(risk);
            best = best.min(risk);
        }
    }
    // A longer render may be unavailable on late standby.
    short.map_or(0., |fallback| best * 0.75 + fallback * 0.25)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::crossfade::preview;

    fn regular() -> Window {
        Window {
            rms: [68; 4],
            bass: [30; 2],
            brightness: -8,
            accents: [0x5555, 0x4444],
        }
    }

    #[test]
    fn equal_edges_can_still_leave_a_hole_or_conflicting_accents() {
        let flat = regular();
        let dip = Window {
            rms: [68, 10, 10, 68],
            ..flat
        };
        let shifted = Window {
            accents: [0xaaaa, 0x2222],
            ..flat
        };
        let bright = Window {
            brightness: 2,
            ..flat
        };
        let thin = Window {
            bass: [5; 2],
            ..flat
        };
        let heavy = Window {
            bass: [95; 2],
            ..flat
        };
        assert_eq!(estimate(&flat, &flat), 0.);
        assert!(estimate(&dip, &dip) > 1.);
        assert!(estimate(&flat, &shifted) > 1.);
        assert!(estimate(&flat, &bright) > 0.3);
        assert!(estimate(&heavy, &thin) > 0.);
        assert_eq!(mismatch(0, 0x5555), 0.);
    }

    #[test]
    fn eight_bars_only_within_the_output_budget_and_on_a_stable_grid() {
        let run = |period: usize, tail| {
            let x: Vec<_> = (0..1200)
                .map(|i| if i % period == 6 { 8000. } else { 800. })
                .collect();
            preview::measure(&x, &x, &x, tail, 8000.).1
        };
        let a = run(36, true);
        let mut b = run(36, false);
        assert!(a.windows.unwrap()[2].is_some());
        assert!(run(50, true).windows.unwrap()[2].is_none());
        let Some(w) = &mut b.windows else { panic!() };
        for v in w[..2].iter_mut().flatten() {
            v.accents = [0xaaaa; 2];
        }
        let first = penalty(&a, &b, Some((167, 167)));
        b.windows.as_mut().unwrap()[2] = None;
        assert!(first > 0. && first < penalty(&a, &b, Some((167, 167))));
        assert_eq!(penalty(&a, &b, Some((167, 84))), 0.);
        b.steady = false;
        assert_eq!(penalty(&a, &b, Some((167, 167))), 0.);
    }
}
