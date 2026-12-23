//! Compare the colour of the overlap against its own endpoints. A
//! level-matched guitar can still arrive much earlier than the handoff.
use super::{Energy, Filter, Levels, Plan, RATE, Render, Stems, Sweep, Trial, smooth};

// Relative to the midrange so a bass swap alone cannot trigger a filter.
fn tilt(a: Energy, b: Energy) -> Option<f32> {
    let mid = a.mid + b.mid;
    (mid > 150. * 150.).then(|| 10. * ((a.high + b.high) / mid).max(0.001).log10())
}

fn endpoints(stems: &Stems) -> Option<[f32; 2]> {
    let n = stems.blocks.len();
    let span = (n / 5).min(20);
    let at = |i| {
        let w = &stems.blocks[i..i + span];
        let [a, b] = [0, 1].map(|s| Energy::mean_blocks(w.iter().map(|p| p[s])));
        tilt(a, b)
    };
    Some([at(0)?, at(n - span)?])
}

fn deviation(stems: &Stems, [start, end]: [f32; 2]) -> Option<(f32, f32)> {
    let n = stems.blocks.len();
    let mut error = 0.;
    let mut step = 0f32;
    let mut recent = [0.; 8];
    for i in 0..n {
        let [a, b] = stems.local(i);
        let value = tilt(a, b)?;
        let target = start + (end - start) * smooth(i as f32 / (n - 1) as f32);
        error += (value - target).abs();
        if i >= 8 {
            step = step.max((value - recent[i % 8]).abs());
        }
        recent[i % 8] = value;
    }
    Some((error / n as f32, step))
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
    if gap < 4.5 {
        return;
    }
    let Some((error, step)) = deviation(&base.stems, edges) else {
        return;
    };
    if error < 1. || step < 2. {
        return;
    }
    let incoming = end > start;
    let depth = (gap * 0.1).clamp(0.45, 0.9);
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
    if trial.preserves_levels(base)
        && let Some((next_error, next_step)) = deviation(&trial.stems, edges)
        && next_error + 0.15 < error
        && next_step + 0.25 < step
    {
        other.info["tone_match"] = true.into();
        *plan = other;
    }
}
