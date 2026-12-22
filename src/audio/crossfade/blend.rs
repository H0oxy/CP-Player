//! Independent level, bass and filter envelopes for a musical handoff.
use super::RATE;
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(super) enum Style {
    Build,
    Highpass,
    Lowpass,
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
    pub(super) fn gains(&self, t: f32) -> (f32, f32) {
        let start = match self.style {
            Style::Build => self.center,
            _ => self.center * 0.56,
        };
        let incoming = smooth(t / start);
        // The bass can change on a single kick. Give the rest of the
        // spectrum room to open and close, even at fast tempos.
        let outgoing = smooth((1. - t) / ((1. - self.center) * 0.56));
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
        let highpass = matches!(self.style, Style::Highpass);
        let mut envelope = Vec::new();
        let mut points = Vec::with_capacity(curve.len());
        let count = curve.len() - 1;
        for (i, &[a, b, x, y]) in curve.iter().enumerate() {
            let t = i as f32 / count as f32;
            let out = smooth((t - self.center) / (1. - self.center));
            let input = match self.style {
                Style::Build => 0.,
                _ => smooth(1. - t / self.center),
            };
            // Only one filter is active at a time. Calculate coefficients
            // here so the device only needs interpolation and a one-pole.
            let wet = input + out;
            let hz = if highpass {
                65. * 16_f32.powf(wet)
            } else {
                16_000. * 0.025_f32.powf(wet)
            };
            let alpha = 1. - (-std::f32::consts::TAU * hz / RATE as f32).exp();
            points.push([alpha, out - input]);
            if i == (envelope.len() * count + 50) / 100 {
                envelope.push([a, b, a - x, b - y, out, input]);
            }
        }
        info["envelope"] = json!(envelope);
        info["style"] = match self.style {
            Style::Build => "build",
            Style::Highpass => "highpass",
            Style::Lowpass => "lowpass",
        }
        .into();
        Sweep {
            points,
            highpass,
            state: [[0.; 2]; 2],
        }
    }
}

pub(super) struct Sweep {
    points: Vec<[f32; 2]>,
    highpass: bool,
    state: [[f32; 2]; 2],
}

impl Sweep {
    pub(super) fn mix(&mut self, mut pair: [f32; 2], ch: usize, at: usize, frac: f32) -> f32 {
        let [alpha, amount] = std::array::from_fn(|i| {
            self.points[at][i] * (1. - frac) + self.points[at + 1][i] * frac
        });
        let side = usize::from(amount < 0.);
        let input = pair[side];
        let low = &mut self.state[side][ch];
        *low += alpha * (input - *low);
        let remove = if self.highpass { *low } else { input - *low };
        pair[side] -= amount.abs() * remove;
        pair[0] + pair[1]
    }
}
