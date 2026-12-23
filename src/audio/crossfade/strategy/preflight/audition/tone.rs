//! Compare the colour of the overlap against its own endpoints. A
//! level-matched guitar can still arrive much earlier than the handoff.
use super::{Energy, Filter, Levels, Plan, RATE, Render, Stems, Sweep, Trial, smooth};

#[cfg(test)]
mod tests;

// Relative to the midrange so a bass swap alone cannot trigger a filter.
fn tilt(mid: f32, high: f32) -> Option<f32> {
    (mid > 150. * 150.).then(|| 10. * (high / mid).max(0.001).log10())
}

fn endpoints(stems: &Stems) -> Option<[f32; 2]> {
    let n = stems.blocks.len();
    let span = (n / 5).min(20);
    let at = |i| {
        let w = &stems.blocks[i..i + span];
        let [a, b] = [0, 1].map(|s| Energy::mean_blocks(w.iter().map(|p| p[s])));
        tilt(a.mid + b.mid, a.high + b.high)
    };
    Some([at(0)?, at(n - span)?])
}

#[derive(Default)]
struct Colour {
    error: f32,
    step: f32,
    contrast: f32,
    bright: [usize; 2],
}

fn deviation(stems: &Stems, [start, end]: [f32; 2]) -> Option<Colour> {
    let n = stems.blocks.len();
    let mut colour = Colour::default();
    let mut recent = [0.; 8];
    for i in 0..n {
        let [a, b] = stems.local(i);
        let value = tilt(a.mid + b.mid, a.high + b.high)?;
        let target = start + (end - start) * smooth(i as f32 / (n - 1) as f32);
        colour.error += (value - target).abs();
        if i >= 8 {
            colour.step = colour.step.max((value - recent[i % 8]).abs());
        }
        recent[i % 8] = value;
        // A bright guitar or synth can stick out inside an overlap
        // between two similarly dark endpoints. Count only the part
        // where both sources contribute audible midrange.
        let share = a.mid / (a.mid + b.mid);
        if !(0.07..=0.93).contains(&share) {
            continue;
        }
        let (Some(left), Some(right)) = (tilt(a.mid, a.high), tilt(b.mid, b.high)) else {
            continue;
        };
        let difference = right - left;
        colour.contrast += (difference.abs() - 3.).max(0.) * 4. * share * (1. - share);
        if value > target + 1. && difference.abs() > 3.5 {
            colour.bright[usize::from(difference > 0.)] += 1;
        }
    }
    colour.error /= n as f32;
    colour.contrast /= n as f32;
    Some(colour)
}

pub(super) fn match_edges(
    plan: &mut Plan,
    base: &Trial,
    tail: &[u8],
    head: &[u8],
    levels: &Levels,
) {
    if plan.frames < 4 * RATE || plan.processing.active() {
        return;
    }
    let Some(edges @ [start, end]) = endpoints(&base.stems) else {
        return;
    };
    let gap = (end - start).abs();
    let Some(original) = deviation(&base.stems, edges) else {
        return;
    };
    if original.error < 0.8 || original.step < 1.5 {
        return;
    }
    let [old, new] = original.bright;
    // At least 650 ms, longer than the 450 ms measurement window:
    // one isolated snare or cymbal cannot call for a long filter.
    let sustained = old.max(new) >= 13 && old.max(new) > old.min(new) * 2;
    let from_edges = gap >= 4.5 && original.error >= 1. && original.step >= 2.;
    let mut best = f32::INFINITY;
    let mut winner = None;
    let mut consider = |incoming: bool, depth: f32, interior: bool| {
        let mut other = plan.clone();
        other.sweep = Some(Sweep::shade(plan.curve.len(), incoming, depth));
        let mode = if incoming {
            Filter::LowIn
        } else {
            Filter::LowOut
        };
        other.info["filter_mode"] = mode.name().into();
        // Opening the filter changes loudness too. Recheck the real mix
        // after compensation, preserving both clocks and the bass exchange.
        Render::new(&other, tail, head, levels).contour_above(&mut other, 1.);
        let trial = Trial::measure(&other, tail, head, levels);
        if !trial.preserves_levels(base) {
            return;
        }
        let Some(next) = deviation(&trial.stems, edges) else {
            return;
        };
        // The largest step can be an unrelated drum hit. In that case
        // require a strong improvement in sustained contrast and measured
        // loudness with no increase at the transient.
        let smoother = next.error + 0.15 < original.error && next.step + 0.25 < original.step;
        let clearer = interior
            && next.error + 0.05 < original.error
            && next.step <= original.step
            && next.contrast < original.contrast * 0.65
            && trial.cost + 0.15 < base.cost;
        if !(smoother || clearer) || (interior && next.contrast >= original.contrast * 0.9) {
            return;
        }
        let score = next.error + 0.3 * next.step + 0.5 * next.contrast;
        if score < best {
            best = score;
            other.info["tone_match"] = true.into();
            winner = Some(other);
        }
    };
    if from_edges {
        consider(end > start, (gap * 0.1).clamp(0.45, 0.9), false);
    }
    if sustained {
        // The exposed side can differ from the final brightness change.
        // When replacing an existing sweep on the same side, removing
        // its opposite half also affects balance. Try a gentler depth.
        if !from_edges || (new > old) != (end > start) {
            consider(new > old, (0.50 + original.contrast * 0.14).min(0.85), true);
        } else if plan.sweep.is_some() && gap >= 6. {
            consider(new > old, 0.45, true);
        }
    }
    if let Some(other) = winner {
        *plan = other;
    }
}
