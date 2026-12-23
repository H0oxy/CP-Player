//! Trade the low end independently of the level curve. On a dense
//! overlap pass the upper band on a different part of the phrase too.
use super::{Passage, Plan, RATE, ratio, smooth};
use crate::audio::crossfade::blend::{Filter, Sweep};

#[derive(Clone, Default)]
pub(in crate::audio::crossfade) struct Treble {
    points: Vec<[f32; 2]>,
    state: [[f32; 2]; 2],
}

impl Treble {
    fn new(n: usize, pivot: f32) -> Self {
        // Let the new high end emerge ahead of the low end. Overlap
        // midrange normally, then soften the remaining old high end.
        let points = (0..=n)
            .map(|i| {
                let t = i as f32 / n as f32;
                [
                    0.85 * smooth((t - pivot) / (1. - pivot)),
                    0.85 * smooth(1. - t / pivot),
                ]
            })
            .collect();
        Self {
            points,
            ..Default::default()
        }
    }

    pub(in crate::audio::crossfade) fn apply(
        &mut self,
        pair: &mut [f32; 2],
        raw: [f32; 2],
        gain: [f32; 2],
        ch: usize,
        at: usize,
        frac: f32,
    ) {
        for side in 0..2 {
            let low = &mut self.state[side][ch];
            *low += 0.3478 * (raw[side] - *low);
            let weight = self.points[at][side] * (1. - frac) + self.points[at + 1][side] * frac;
            pair[side] -= gain[side] * weight * (raw[side] - *low);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Eq {
    None,
    Swap,
    ThreeBand,
    Fast,
    Gentle,
    Open,
    Fade,
}

impl Eq {
    fn name(self, pivot: f32) -> &'static str {
        match self {
            Self::None => "none",
            Self::Swap if pivot < 0.38 => "early",
            Self::Swap if pivot > 0.62 => "late",
            Self::Swap => "middle",
            Self::ThreeBand => "three_band",
            Self::Fast => "quick_cut",
            Self::Gentle => "smooth_cut",
            Self::Open => "bass_in",
            Self::Fade => "bass_out",
        }
    }
}

pub(super) fn choose(plan: &mut Plan, a: &Passage, b: &Passage) {
    let n = plan.curve.len() - 1;
    let mut pivot = plan.info["pivot"].as_f64().unwrap_or(0.5) as f32;
    let mut width = plan.info["bass_width"].as_f64().unwrap_or(0.4) as f32;
    let left = a.total.bass();
    let right = b.total.bass();
    let sync = plan.info["matched"] == true;
    let eq = if left.max(right) < 0.075 {
        Eq::None
    } else if plan.sweep.is_some() {
        // Keep the crossover tied to the detected break or kick.
        Eq::Swap
    } else if left < 0.085 {
        Eq::Open
    } else if right < 0.085 {
        Eq::Fade
    } else if a.total.brightness().min(b.total.brightness()) > 0.045
        && a.foreground.min(b.foreground) > 0.26
        && plan.frames >= 3 * RATE
    {
        Eq::ThreeBand
    } else if sync {
        Eq::Swap
    } else if a.change() < 0.45 && b.change() < 1.6 {
        pivot = 0.35;
        width = 0.45;
        Eq::Swap
    } else if b.change() > 2.2 && a.change() > 0.65 {
        pivot = 0.65;
        width = 0.45;
        Eq::Swap
    } else if left.min(right) > 0.52
        && plan.beat_frames.is_some()
        && plan.info["bpm_in"].is_number()
    {
        // Keep at most one kick on each side of the crossing.
        width = (0.45 * RATE as f32 / plan.frames as f32).clamp(0.06, 0.25);
        Eq::Fast
    } else if plan.beat_frames.is_none() && left.max(right) < 0.47 {
        width = 0.72;
        Eq::Gentle
    } else {
        Eq::Swap
    };
    if eq == Eq::ThreeBand {
        plan.processing.treble = Some(Treble::new(n, pivot));
    }
    for (i, [old, new, x, y]) in plan.curve.iter_mut().enumerate() {
        let t = i as f32 / n as f32;
        let low = smooth(0.5 + (t - pivot) / width);
        [*x, *y] = match eq {
            Eq::None => [0., 0.],
            Eq::Open => [0., *new * smooth(1. - t / 0.8)],
            Eq::Fade => [*old * smooth((t - 0.2) / 0.8), 0.],
            _ => [(*old - (1. - low)).max(0.), (*new - low).max(0.)],
        };
    }
    plan.info["eq_mode"] = eq.name(pivot).into();
    plan.info["bass"] = (eq != Eq::None).into();
    if matches!(eq, Eq::None | Eq::Open | Eq::Fade) {
        plan.info.as_object_mut().unwrap().remove("pivot");
        plan.info.as_object_mut().unwrap().remove("bass_width");
    } else {
        plan.info["pivot"] = pivot.into();
        plan.info["bass_width"] = width.into();
    }
    if eq == Eq::ThreeBand || plan.sweep.is_some() || plan.frames < 2 * RATE {
        return;
    }
    if let Some(mode) = filter(a, b, sync) {
        plan.sweep = Some(Sweep::new(mode, 0.5, n + 1));
        plan.info["filter_mode"] = mode.name().into();
    }
}

fn filter(a: &Passage, b: &Passage, sync: bool) -> Option<Filter> {
    use Filter::*;
    let bright = ratio(a.first.high, b.first.high);
    let boom = ratio(a.first.low, b.first.low);
    let hot = ratio(b.first.power(), a.first.power());
    let broken = a.change() < 0.64;
    let treble = a.last.brightness();
    // Reject a dramatic sweep on an unmatched, balanced crossfade.
    if treble > 0.25 && a.last.bass() < 0.1 && broken && a.foreground < 0.25 {
        Some(AirOut)
    } else if sync && a.total.bass() > 0.52 && b.total.bass() > 0.52 {
        Some(HighBoth)
    } else if sync && b.first.brightness() > 0.10 && treble > 0.10 {
        Some(LowBoth)
    } else if hot > 1.3 && boom < 0.45 && treble > 0.12 {
        Some(HighInLowOut)
    } else if hot > 1.25 && boom < 0.38 {
        Some(HighIn)
    } else if bright < 0.38 && hot > 1.15 && b.foreground < 0.55 {
        Some(LowIn)
    } else if broken && a.last.bass() > 0.78 && b.last.bass() > 0.35 {
        Some(HighOut)
    } else if a.last.bass() > 0.67 && b.change() > 1.6 {
        Some(SoftHighOut)
    } else if treble > 0.17 && b.foreground > 0.55 && a.last.bass() < 0.3 {
        Some(LowOut)
    } else {
        None
    }
}
