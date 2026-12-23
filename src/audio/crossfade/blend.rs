//! Independent level, bass and filter envelopes for a musical handoff.
use super::RATE;
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(super) enum Style {
    Drums { beats: usize },
    Phrase,
    Build,
    Highpass,
    Lowpass,
    Overlap,
    Lead { hold: f32 },
}

pub(super) struct Blend {
    pub style: Style,
    pub center: f32,
    pub width: f32,
    // Balance of the two recordings on either side of the change.
    pub balance: [f32; 2],
}

fn smooth(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

impl Blend {
    pub(super) fn lead(ratio: f32, onset: f32, residual: f32, backing: f32, strength: f32) -> Self {
        // A backing that falls away just before the first syllable leaves
        // a double fade. Sustain the old part a little longer, especially
        // when the first word comes in as loud as the outgoing passage.
        let hold = smooth((0.72 - backing) / 0.4) * (1. + 0.5 * smooth((strength - 0.7) / 0.2));
        Self {
            style: Style::Lead { hold },
            center: onset * 0.5,
            width: onset * 0.25,
            balance: [ratio.min(1.).sqrt(), residual],
        }
    }

    pub(super) fn overlap(ratio: f32) -> Self {
        Self {
            style: Style::Overlap,
            center: 0.5,
            width: 0.25,
            // Reserve room for the entrance as its level comes up.
            balance: [ratio.sqrt(); 2],
        }
    }

    pub(super) fn gains(&self, t: f32) -> (f32, f32) {
        if matches!(self.style, Style::Phrase) {
            // Let the first fill through, then spread the rest of the
            // equal-power handoff across the longer passage.
            let rise = 0.26 * smooth(t / 0.12) + 0.74 * smooth(t / 0.85);
            return (rise * std::f32::consts::FRAC_PI_2).sin_cos();
        }
        if let Style::Drums { beats } = self.style {
            let x = t / self.center;
            // On a long overlap let the filtered attacks through first.
            // Bring the new phrase forward over the last two beats so
            // both voices do not compete for several bars.
            let (input, hold) = if beats >= 12 {
                let open = smooth(1. - (1. - x) * beats as f32 / 2.);
                (0.32 * smooth(x) + 0.68 * open, 1. - 4. / beats as f32)
            } else {
                (smooth(x), 0.56)
            };
            let hold = hold * self.center;
            let output = 1. - smooth((t - hold) / (1. - hold));
            let gain = (1. + (input * output * self.balance[0]).powi(2))
                .sqrt()
                .recip();
            return (input * gain, output * gain);
        }
        if let Style::Lead { hold } = self.style {
            // Finish opening the incoming channel before the lead. Let the
            // old one decay quietly through the attack, without pumping
            // between syllables or suppressing the new voice.
            let onset = 2. * self.center;
            let [balance, residual] = self.balance;
            if t >= onset {
                let decay = smooth((1. - t) / (1. - onset).max(0.001));
                return (1., residual * decay);
            }
            let input = smooth(t / self.center);
            let remaining = ((1. - t / onset) / 0.8).min(1.);
            let release = remaining + hold * (remaining.sqrt() - remaining);
            // Start the last taper earlier for a stronger hold. The
            // extra sustain must not end in a sharper drop at the word.
            let taper = 9. + 35. * hold.min(1.) / hold.max(1.);
            let output = residual
                + (1. - residual)
                    * (release * std::f32::consts::FRAC_PI_2).sin()
                    * smooth(remaining * taper);
            let gain = (1. + ((output - residual) * input * balance).powi(2))
                .sqrt()
                .recip();
            return (gain * input, gain * output);
        }
        // Use the entire half-phrase to open and close each part.
        // A high-pass entrance must fill a dying ending sooner.
        let start = match self.style {
            Style::Highpass => self.center * 0.6,
            _ => self.center,
        };
        let incoming = smooth(t / start);
        let outgoing = smooth((1. - t) / (1. - self.center));
        // Two equally loud parts need 3 dB of headroom. Keep the stronger
        // part close to unity when the other one has already died away.
        let [before, after] = self.balance;
        let balance = before + (after - before) * smooth(0.5 + (t - self.center) / 0.35);
        let gain = (1. + (incoming * outgoing * balance).powi(2))
            .sqrt()
            .recip();
        (incoming * gain, outgoing * gain)
    }

    pub(super) fn prepare(self, curve: &[[f32; 4]], info: &mut Value) -> Sweep {
        let (style, filter) = match self.style {
            Style::Drums { .. } => ("drums", Filter::HighBoth),
            Style::Phrase => ("phrase", Filter::HighInLowOut),
            Style::Build => ("build", Filter::LowOut),
            Style::Highpass => ("highpass", Filter::HighBoth),
            Style::Lowpass => ("lowpass", Filter::LowBoth),
            Style::Overlap => ("overlap", Filter::LowInHighOut),
            Style::Lead { .. } => ("lead", Filter::LowInHighOut),
        };
        info["style"] = style.into();
        let sweep = Sweep::new(filter, self.center, curve.len());
        info["filter_mode"] = filter.name().into();
        info["envelope"] = envelope(curve, Some(&sweep));
        sweep
    }
}

pub(super) fn envelope(curve: &[[f32; 4]], sweep: Option<&Sweep>) -> Value {
    let n = curve.len() - 1;
    let count = n.min(100);
    let rows: Vec<_> = (0..=count)
        .map(|i| {
            let at = (i * n + count / 2) / count;
            let [a, b, x, y] = curve[at];
            let wet = sweep.map_or(0., |s| s.points[at][1]);
            [a, b, a - x, b - y, wet.max(0.), (-wet).max(0.)]
        })
        .collect();
    json!(rows)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Filter {
    LowOut,
    LowIn,
    LowBoth,
    LowInHighOut,
    HighOut,
    HighIn,
    HighBoth,
    HighInLowOut,
    SoftHighOut,
    AirOut,
}

impl Filter {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::LowOut => "low_out",
            Self::LowIn => "low_in",
            Self::LowBoth => "low_both",
            Self::LowInHighOut => "low_in_high_out",
            Self::HighOut => "high_out",
            Self::HighIn => "high_in",
            Self::HighBoth => "high_both",
            Self::HighInLowOut => "high_in_low_out",
            Self::SoftHighOut => "soft_high_out",
            Self::AirOut => "air_out",
        }
    }

    // One active side at a time. Both are dry at the crossover.
    fn amounts(self, t: f32, center: f32) -> (f32, f32) {
        use Filter::*;
        let out = smooth((t - center) / (1. - center));
        let input = smooth(1. - t / center);
        match self {
            LowIn | HighIn => (0., input),
            LowOut | HighOut | AirOut => (out, 0.),
            SoftHighOut => (out * 0.5, 0.),
            _ => (out, input),
        }
    }
}

#[derive(Clone)]
pub(super) struct Sweep {
    points: Vec<[f32; 2]>,
    highpass: [bool; 2],
    state: [[f32; 2]; 2],
}

impl Sweep {
    // Let the brighter part meet the darker one before revealing its
    // full top end. Leave a dry component for the initial drum attack.
    pub(super) fn shade(count: usize, incoming: bool, depth: f32) -> Self {
        let points = (0..count)
            .map(|i| {
                let t = i as f32 / (count - 1) as f32;
                let position = if incoming { t } else { 1. - t };
                let amount = 1. - smooth((position - 0.18) / 0.82);
                let wet = amount * depth;
                let hz = 16000. * (950. / 16000_f32).powf(amount);
                let alpha = 1. - (-std::f32::consts::TAU * hz / RATE as f32).exp();
                [alpha, if incoming { -wet } else { wet }]
            })
            .collect();
        Self {
            points,
            highpass: [false; 2],
            state: [[0.; 2]; 2],
        }
    }

    pub(super) fn new(mode: Filter, center: f32, count: usize) -> Self {
        use Filter::*;
        let highpass = [
            matches!(
                mode,
                HighOut | HighBoth | LowInHighOut | SoftHighOut | AirOut
            ),
            matches!(mode, HighIn | HighBoth | HighInLowOut),
        ];
        let points = (0..count)
            .map(|i| {
                let (out, input) = mode.amounts(i as f32 / (count - 1) as f32, center);
                let wet = input + out;
                let hz = if mode == AirOut {
                    // Use the recording's own cymbals and room sound.
                    180. * 28_f32.powf(wet)
                } else if highpass[usize::from(input > 0.)] {
                    65. * 16_f32.powf(wet)
                } else {
                    16_000. * 0.025_f32.powf(wet)
                };
                let alpha = 1. - (-std::f32::consts::TAU * hz / RATE as f32).exp();
                [alpha, out - input]
            })
            .collect();
        Self {
            points,
            highpass,
            state: [[0.; 2]; 2],
        }
    }

    pub(super) fn process(
        &mut self,
        mut pair: [f32; 2],
        ch: usize,
        at: usize,
        frac: f32,
    ) -> [f32; 2] {
        let [alpha, amount] = std::array::from_fn(|i| {
            self.points[at][i] * (1. - frac) + self.points[at + 1][i] * frac
        });
        let side = usize::from(amount < 0.);
        let input = pair[side];
        let low = &mut self.state[side][ch];
        *low += alpha * (input - *low);
        let remove = if self.highpass[side] {
            *low
        } else {
            input - *low
        };
        pair[side] -= amount.abs() * remove;
        pair
    }

    #[cfg(test)]
    fn mix(&mut self, pair: [f32; 2], ch: usize, at: usize, frac: f32) -> f32 {
        self.process(pair, ch, at, frac).iter().sum()
    }
}

#[test]
fn dipping_backing_sustains_the_old_part_before_but_never_over_the_voice() {
    let steady = Blend::lead(0.45, 0.8, 0.17, 0.9, 0.6);
    let dip = Blend::lead(0.45, 0.8, 0.17, 0.25, 0.6);
    let strong = Blend::lead(0.45, 0.8, 0.17, 0.25, 1.);
    assert!(strong.gains(0.73).1 > dip.gains(0.73).1);
    assert!(dip.gains(0.73).1 > 1.4 * steady.gains(0.73).1);
    assert_eq!(dip.gains(0.8), (1., 0.17));
    for i in 800..=1000 {
        let t = i as f32 / 1000.;
        assert_eq!(dip.gains(t), steady.gains(t));
        assert_eq!(strong.gains(t), steady.gains(t));
    }
    for backing in [0.2, 0.45, 0.65, 1.] {
        let blend = Blend::lead(0.45, 0.8, 0.17, backing, 1.);
        let mut last = 1.;
        for i in 0..=1000 {
            let old = blend.gains(i as f32 / 1000.).1;
            assert!((0. ..=last + 1e-6).contains(&old));
            assert!(last - old < 0.025);
            last = old;
        }
        assert_eq!(last, 0.);
    }
}

#[test]
fn overlap_filters_only_the_entering_highs_and_exiting_lows() {
    let mut sweep = Blend::overlap(0.4).prepare(&[[1., 1., 0., 0.]; 101], &mut json!({}));
    // At entry a single sample impulse is softened on the new side.
    assert!(sweep.mix([0., 1.], 0, 0, 0.) < 0.1);
    assert_eq!(sweep.mix([1., 0.], 1, 0, 0.), 1.);
    assert_eq!(sweep.mix([1., -1.], 0, 50, 0.), 0.);
    // At exit the old side rejects DC while the new side stays dry.
    for _ in 0..100 {
        sweep.mix([1., 0.], 0, 99, 1.);
    }
    assert!(sweep.mix([1., 0.], 0, 99, 1.).abs() < 0.001);
    assert_eq!(sweep.mix([0., 1.], 1, 99, 1.), 1.);
}
