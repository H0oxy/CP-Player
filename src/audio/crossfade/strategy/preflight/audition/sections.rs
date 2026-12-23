//! Compare complete musical entries with the original playback plan.
use super::{Filter, HOP, Levels, Plan, Render, Sweep, Trial, center, masking, smooth};

// Reduce a handoff step on the time scale where it was measured. Work
// on 50 ms powers, then verify the winning ramp on actual stereo PCM.
// The two sources keep the same relative balance and bass handoff.
fn level_section(render: &Render, plan: &mut Plan) -> bool {
    let (begin, n) = (render.start, render.count);
    if begin < 10 || n < 50 || render.blocks.len() < begin + n + 10 {
        return false;
    }
    let mut gain = vec![0f32; n + 1];
    let mut best = gain.clone();
    let mut loss = f32::INFINITY;
    // Keep headroom for the loudest sample on either side of this knot.
    let cap: Vec<_> = (0..=n)
        .map(|i| {
            let at = begin + i;
            let peak = render.blocks[at - 2..at + 2]
                .iter()
                .map(|w| w.peak)
                .fold(1., f32::max);
            (20. * (29500. / peak).log10()).clamp(0., 3.)
        })
        .collect();
    for _ in 0..12 {
        let power: Vec<_> = render
            .blocks
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let k = i.saturating_sub(begin).min(n);
                w.weighted * 10f32.powf((gain[k] + gain[(k + 1).min(n)]) / 20.)
            })
            .collect();
        let mut worst = (0., 0., 0., 0.);
        let mut risk = 0.;
        for (span, target) in [(8, 2.4), (20, 1.8)] {
            let mut max = 0f32;
            for at in begin.max(span)..=(begin + n).min(power.len() - span) {
                let left = power[at - span..at].iter().sum::<f32>();
                let right = power[at..at + span].iter().sum::<f32>();
                if left.min(right) < 0.00005 * (span * HOP) as f32 {
                    continue;
                }
                let step = 10. * (right / left).log10();
                max = max.max(step.abs());
                let excess = step.abs() - target;
                if excess > worst.0 {
                    worst = (excess, (at - begin) as f32, span as f32, step.signum());
                }
            }
            risk += max;
        }
        let (excess, at, width, sign) = worst;
        if risk < loss {
            best.copy_from_slice(&gain);
            loss = risk;
        }
        if excess < 0.15 {
            break;
        }
        // Tilt the two windows gradually towards each other. Limit
        // changes to 0.6 dB per 50 ms even for a short percussive fill.
        for (i, v) in gain.iter_mut().enumerate() {
            let x = (i as f32 - at) / width;
            if x.abs() < 1.25 {
                let change = sign * (x * std::f32::consts::PI / 1.25).sin() * excess.min(1.);
                let taper = smooth(i.min(n - i) as f32 / 8.);
                *v = (*v - change).clamp(-3. * taper, cap[i].min(3. * taper));
            }
        }
        for i in 1..n {
            gain[i] = gain[i]
                .clamp(gain[i - 1] - 0.6, gain[i - 1] + 0.6)
                .min(cap[i]);
        }
        for i in (1..n).rev() {
            gain[i] = gain[i]
                .clamp(gain[i + 1] - 0.6, gain[i + 1] + 0.6)
                .min(cap[i]);
        }
    }
    let peak = best.iter().map(|x| x.abs()).fold(0., f32::max);
    if peak < 0.35 {
        return false;
    }
    let count = plan.curve.len() - 1;
    for (i, row) in plan.curve.iter_mut().enumerate().take(count).skip(1) {
        let t = i as f32 * n as f32 / count as f32;
        let k = (t as usize).min(n - 1);
        let amount = best[k] + (best[k + 1] - best[k]) * (t - k as f32);
        let scale = 10f32.powf(amount / 20.);
        for v in row {
            *v *= scale;
        }
    }
    plan.info["section_db"] = peak.into();
    true
}

// Only move a repeated pickup when the new downbeat also works in
// the rendered mix. Include gain recovery, foreground overlap and peaks.
pub(in crate::audio::crossfade) fn best_pickup(
    local: &Plan,
    candidates: impl Iterator<Item = Plan>,
    tail: &[u8],
    head: &[u8],
    levels: &Levels,
) -> Option<Plan> {
    let old = Trial::measure(local, tail, head, levels);
    let matched = local.info["matched"] == true;
    candidates
        .filter_map(|mut plan| {
            let score = rate(&old, matched, &mut plan, tail, head, levels)?;
            Some((score, plan))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, plan)| plan)
}

fn rate(
    old: &Trial,
    matched: bool,
    later: &mut Plan,
    tail: &[u8],
    head: &[u8],
    levels: &Levels,
) -> Option<f32> {
    let original = (later.info["entry_section"] != "rise").then(|| later.clone());
    Render::new(later, tail, head, levels).contour(later);
    let mut new = Trial::measure(later, tail, head, levels);
    // When the pickup gives way to a louder section, test keeping
    // the bass out until the incoming backing can support it.
    if (new.jump > old.jump + 0.12 || new.cost > old.cost + 0.35)
        && later.processing.treble.is_none()
        && later.processing.effect.is_none()
    {
        let mut trial = later.clone();
        let k = trial.curve.len() - 1;
        trial.sweep = Some(Sweep::new(Filter::HighBoth, 0.5, k + 1));
        trial.info["filter_mode"] = Filter::HighBoth.name().into();
        new.balance(&mut trial, false);
        Render::new(&trial, tail, head, levels).contour_above(&mut trial, 1.4);
        let check = Trial::measure(&trial, tail, head, levels);
        if check.score < new.score {
            new = check;
            *later = trial;
        }
    }
    if let Some(original) = &original {
        for filter in [None, Some(Filter::LowInHighOut)] {
            let mut other = original.clone();
            other.sweep = filter.map(|f| Sweep::new(f, 0.5, other.curve.len()));
            if let Some(f) = filter {
                other.info["filter_mode"] = f.name().into();
            } else {
                other.info.as_object_mut().unwrap().remove("filter_mode");
            }
            Render::new(&other, tail, head, levels).contour_above(&mut other, 1.3);
            if later.info["entry_section"] == "hook" {
                level_section(&Render::new(&other, tail, head, levels), &mut other);
            }
            let trial = Trial::measure(&other, tail, head, levels);
            if trial.score < new.score {
                new = trial;
                *later = other;
            }
        }
    }
    if later.info["entry_section"] != "rise"
        && new.steps[0] > 3.
        && later.info.get("section_db").is_none()
    {
        let mut other = later.clone();
        let render = Render::new(later, tail, head, levels);
        if level_section(&render, &mut other) {
            let trial = Trial::measure(&other, tail, head, levels);
            if trial.score < new.score && trial.stems.peak <= new.stems.peak.max(31000.) {
                new = trial;
                *later = other;
            }
        }
    }
    if later.info["entry_section"] == "hook"
        && let Some(original) = original
        && let Some((hit, period)) = original.center_beat
        && original.processing.effect.is_none()
    {
        let mut other = original;
        center::shape(&mut other, hit, period, false);
        level_section(&Render::new(&other, tail, head, levels), &mut other);
        let test = Trial::measure(&other, tail, head, levels);
        if test.score < new.score && test.stems.peak <= new.stems.peak.max(31000.) {
            new = test;
            *later = other;
        }
    }
    let lock = !matched
        && later.info["matched"] == true
        && (new.jump < 0.43
            || new.jump < old.jump + 0.18
                && new.steps[0] < old.steps[0]
                && new.steps[1] < old.steps[1])
        && new.steps[1] < old.steps[1] + 0.12;
    let short_margin = if lock { 1. } else { 0.65 };
    let margin = if lock {
        1.0
    } else if matched {
        0.35
    } else {
        0.65
    };
    // A musical change can have a sharper drum transient even when
    // the sustained step is lower. Only trade it for less masking.
    let saved = (masking(&old.stems) - masking(&new.stems)).clamp(0., 2.);
    (new.stems.peak <= old.stems.peak.max(31000.)
        && new.collision <= old.collision + 0.02
        && new.steps[0] <= old.steps[0] + short_margin + 0.45 * saved
        && new.steps[1] <= old.steps[1] + 0.65
        && new.score <= old.score + margin + 0.75 * saved)
        .then_some(new.score - 0.75 * saved)
}

#[test]
fn the_section_ramp_keeps_the_dry_edges_and_tames_a_sustained_level_step() {
    use crate::audio::{FRAME, RATE};
    let pcm: Vec<_> = (0..8 * RATE)
        .flat_map(|i| {
            let amplitude = if i < 4 * RATE { 2800. } else { 6500. };
            let sample =
                (amplitude * (i as f64 * std::f64::consts::TAU * 330. / RATE as f64).sin()) as i16;
            sample.to_le_bytes().repeat(FRAME / 2)
        })
        .collect();
    let mut plan = Plan::plain(6 * RATE).unwrap();
    plan.leading = RATE;
    plan.trailing = RATE;
    let original = plan.curve.clone();
    let render = |p: &Plan| Render::new(p, &pcm, &pcm, &(None, None));
    let before = render(&plan);
    assert!(level_section(&before, &mut plan));
    assert!(render(&plan).cost() + 0.5 < before.cost());
    assert_eq!(original.first(), plan.curve.first());
    assert_eq!(original.last(), plan.curve.last());
    assert!(plan.info["section_db"].as_f64().unwrap() <= 3.);
    for (a, b) in original.iter().zip(&plan.curve) {
        assert!((a[0] * b[1] - a[1] * b[0]).abs() < 0.0001);
    }
}
