//! Short ambience and rhythmic replies need a measured empty space.
//! Do not stack them on a loop or a prominent centre line.
use super::{Passage, Plan, RATE, STEP};
use crate::audio::crossfade::effects::{Effect, Processor};

fn reply(a: &Passage, b: &Passage, beat: usize) -> Option<usize> {
    // Estimate how much of a reply lands on a quieter part of both
    // sources. A repeat on top of a fresh attack scores poorly.
    let floor = a.first.power().min(b.last.power()) * 0.32;
    let mut best = 0.1;
    let mut choice = None;
    for quarters in [2, 3, 4] {
        let delay = (quarters * beat + 2 * STEP) / (4 * STEP);
        if delay == 0 || delay * 3 >= a.blocks.len() {
            continue;
        }
        let mut support = 0.;
        let mut total = 1.;
        for (i, tap) in a.blocks[..a.blocks.len() - delay].iter().enumerate() {
            let at = i + delay;
            let source = tap.power();
            let dry = a.blocks[at].power() + b.blocks[at].power();
            total += source;
            if dry < floor {
                support += source * (1. - dry / floor);
            }
        }
        let score = support / total;
        if score > best {
            best = score;
            choice = Some(quarters);
        }
    }
    choice
}

fn choose(plan: &Plan, a: &Passage, b: &Passage) -> Option<(Effect, usize)> {
    use Effect::*;
    if plan.frames < 2 * RATE
        || a.foreground > 0.26
        || b.foreground > 0.46
        || a.first.power().min(b.last.power()) < 200. * 200.
    {
        return None;
    }
    let drop = a.change();
    let cut = b.change() > 1.75;
    if let Some(beat) = plan.beat_frames
        && (plan.info["matched"] == true || plan.info["bpm_in"].is_null())
        && let Some(part) = reply(a, b, beat)
    {
        return Some((
            match (part, cut, drop > 0.64) {
                (2, true, true) => DelayHalfCut,
                (3, true, true) => DelayThreeQuarterCut,
                (2, true, _) => EchoHalfCut,
                (3, true, _) => EchoThreeQuarterCut,
                (_, true, _) => EchoOneCut,
                (2, false, _) => EchoHalfFade,
                (3, false, _) => EchoThreeQuarterFade,
                _ => EchoOneFade,
            },
            0,
        ));
    }
    if drop > 0.62 || a.total.bass() > 0.68 || a.total.brightness() < 0.025 {
        return None;
    }
    let n = a.blocks.len();
    let open = |i: usize| {
        let dry = a.local(i).power() + b.local(i).power();
        let prior = a.local(i.saturating_sub(6));
        // A rapid release under a much quieter recording can leave a
        // hole even when the new backing is already at its normal level.
        dry < 0.34 * a.first.power().min(b.last.power())
            || (dry < 0.18 * prior.power() && !prior.foreground())
    };
    let space = (n / 5..n - n / 8).find(|&i| open(i) && open(i + 1))?;
    Some((
        if space < n / 2 && open(n / 3) {
            ReverbMid
        } else if cut {
            ReverbCut
        } else {
            ReverbFade
        },
        space * STEP,
    ))
}

pub(super) fn apply(plan: &mut Plan, a: &Passage, b: &Passage) {
    if let Some((mode, space)) = choose(plan, a, b)
        && let Some(mut fx) = Processor::new(mode, plan.frames, plan.beat_frames.unwrap_or(0))
    {
        fx.focus(space);
        plan.info["effect"] = fx.effect.name().into();
        plan.processing.effect = Some(Box::new(fx));
    }
}
