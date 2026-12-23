//! Compare level curves on the chosen section. A fast change still
//! needs a soft attack and release. A quiet voice wins over a long overlap.
use super::{Energy, Passage, Plan, RATE, ratio, smooth};

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Volume {
    Adaptive,
    Slow,
    Overlap,
    RiseFall,
    FastIn,
    FastOut,
    Centre,
    Smooth,
    Build,
}

impl Volume {
    fn name(self) -> &'static str {
        match self {
            Self::Adaptive => "adaptive",
            Self::Slow => "slow",
            Self::Overlap => "overlap",
            Self::RiseFall => "rise_fall",
            Self::FastIn => "quick_in",
            Self::FastOut => "quick_out",
            Self::Centre => "middle",
            Self::Smooth => "smooth",
            Self::Build => "build",
        }
    }

    fn gains(self, t: f32, base: [f32; 2], balance: f32) -> [f32; 2] {
        let power = |u: f32| {
            let (b, a) = (u * std::f32::consts::FRAC_PI_2).sin_cos();
            [a.max(0.), b]
        };
        let open = |start: f32, width: f32| smooth((t - start) / width);
        let (a, b) = match self {
            Self::Adaptive => return base,
            Self::Slow => return power(t),
            Self::Smooth => return power(smooth(t)),
            Self::Centre => return power(open(0.31, 0.38)),
            Self::Overlap => (1. - open(0.48, 0.52), open(0., 0.52)),
            Self::RiseFall => (1. - open(0.24, 0.76), open(0., 0.76)),
            Self::FastIn => (1. - open(0.05, 0.95), open(0., 0.32)),
            Self::FastOut => (1. - open(0.68, 0.32), open(0., 0.95)),
            Self::Build => (1. - open(0.58, 0.42), open(0., 0.68)),
        };
        // Reserve headroom for two sustained parts, but stay close to
        // unity if one of the performers is much quieter.
        let w = (1. + (a * b * balance).powi(2)).sqrt().recip();
        [a * w, b * w]
    }
}

struct Sample {
    t: f32,
    base: [f32; 2],
    left: Energy,
    right: Energy,
    target: f32,
}

// Weight by band to avoid silencing a voice for a large sub-bass note.
pub(super) fn power(e: Energy) -> f32 {
    0.35 * e.low + e.mid + 1.6 * e.high
}

fn db(energy: f32) -> f32 {
    10. * energy.max(1.).log10()
}

fn score(mode: Volume, samples: &[Sample], balance: f32) -> f32 {
    let mut previous = None::<f32>;
    let mut risk = 0.;
    let mut largest = 0f32;
    for s in samples {
        let [a, b] = mode.gains(s.t, s.base, balance);
        let old = a * a * power(s.left);
        let new = b * b * power(s.right);
        let level = db(old + new);
        let error = level - s.target;
        let delta = level - previous.unwrap_or(level);
        previous = Some(level);
        largest = largest.max(error.abs().min(12.));
        // A brief silence in both recordings is not a request for gain.
        risk += error.abs().min(8.) + 0.4 * delta.abs().min(4.);
        if s.left.foreground() && s.right.foreground() {
            risk += 2.4 * old.min(new) / (old + new).max(1.);
        }
    }
    risk / samples.len() as f32 + 0.09 * largest
}

pub(super) fn choose(plan: &mut Plan, a: &Passage, b: &Passage) {
    use Volume::*;
    let n = plan.curve.len() - 1;
    let relative = ratio(power(a.total), power(b.total)).clamp(0.05, 20.);
    let balance = relative.min(1. / relative);
    let from = db(power(a.first));
    let to = db(power(b.last));
    let samples: Vec<_> = (0..a.blocks.len())
        .step_by(2)
        .map(|i| {
            let t = (i as f32 + 0.5) / a.blocks.len() as f32;
            let [out, input, ..] = plan.curve[(t * n as f32).round() as usize];
            Sample {
                t,
                base: [out, input],
                left: a.local(i),
                right: b.local(i),
                target: from + (to - from) * smooth(t),
            }
        })
        .collect();
    let mut best = score(Adaptive, &samples, balance);
    let mut chosen = Adaptive;
    for mode in [
        Slow, Smooth, RiseFall, Overlap, FastIn, FastOut, Build, Centre,
    ] {
        // Prefer the existing measured phrase when the improvement is
        // within the uncertainty of the short-window power model.
        let penalty = match mode {
            FastIn | FastOut | Centre => 0.36,
            Overlap | Build => 0.23,
            _ => 0.12,
        } + if plan.sweep.is_some() { 0.24 } else { 0. };
        if plan.frames < 3 * RATE && matches!(mode, FastIn | FastOut | Centre | Build) {
            continue;
        }
        let cost = score(mode, &samples, balance) + penalty;
        if cost < best {
            best = cost;
            chosen = mode;
        }
    }
    if chosen != Adaptive {
        for (i, [a, b, ..]) in plan.curve.iter_mut().enumerate() {
            [*a, *b] = chosen.gains(i as f32 / n as f32, [*a, *b], balance);
        }
    }
    plan.info["volume_mode"] = if chosen == Adaptive {
        match plan.info["style"].as_str() {
            Some("overlap" | "highpass" | "lowpass") => "overlap",
            Some("build") => "rise_fall",
            _ => chosen.name(),
        }
    } else {
        chosen.name()
    }
    .into();
}

#[test]
fn all_volume_paths_start_dry_and_finish_at_unity() {
    use Volume::*;
    for shape in [
        Slow, Smooth, RiseFall, Overlap, FastIn, FastOut, Build, Centre,
    ] {
        for room in [0.05, 0.55, 1.] {
            let gains = |t| shape.gains(t, [0.; 2], room);
            assert_eq!(gains(0.), [1., 0.]);
            assert_eq!(gains(1.), [0., 1.]);
            let mut last = gains(0.);
            for i in 1..=1000 {
                let v = gains(i as f32 / 1000.);
                for (x, y) in last.into_iter().zip(v) {
                    assert!((0. ..=1.).contains(&y));
                    assert!((x - y).abs() < 0.008, "{shape:?}");
                }
                assert!(v[0].hypot(v[1]) >= 0.88);
                last = v;
            }
        }
    }
}
