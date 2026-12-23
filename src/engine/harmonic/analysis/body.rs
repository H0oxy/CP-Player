//! A last resort for an unmetered opening and ending. Inspect two
//! independent stretches of music inside a locally available recording.
//! This supplies a track tempo only. It never sets an edge's beat grid.
use super::{FRAME, Profile, TAU};

const WITH_BODY: u8 = super::MEASUREMENT_VERSION + 1;

impl Profile {
    pub(in crate::engine::harmonic) fn needs_body(self, seconds: f64) -> bool {
        seconds >= 72.
            && self.measurement_version < WITH_BODY
            && self.bpm.is_none()
            && self.detailed()
            && self
                .head
                .zip(self.tail)
                .is_some_and(|(a, b)| a.bpm.is_none() && b.bpm.is_none())
    }

    pub(in crate::engine::harmonic) fn playback_ready(self, seconds: f64) -> bool {
        self.detailed() && !self.needs_body(seconds)
    }

    pub(in crate::engine::harmonic) fn check_body(&mut self, body: &Body) {
        self.bpm = self.bpm.or_else(|| body.tempo());
        // Silence or an uncertain pulse is also a completed attempt.
        self.measurement_version = WITH_BODY;
    }
}

type Rise = [f32; 3];

pub(crate) struct Body(Vec<Rise>);

impl Body {
    // At playback the existing tail ring contains seconds 24–48 just
    // before its first wrap. Retain only the positive changes of level
    // in the three bands (under 29 kB). Defer the search until EOF.
    pub(crate) fn new(pcm: &[u8]) -> Self {
        let mut previous = 0.;
        let mut low = 0.;
        let mut history = [[0.; 3]; 3];
        let mut rises = Vec::with_capacity(pcm.len() / (FRAME * 2));
        for (i, frame) in pcm.as_chunks::<{ FRAME * 2 }>().0.iter().enumerate() {
            let mut power = [0.; 3];
            for &sample in frame.as_chunks::<2>().0 {
                let v = f32::from(i16::from_le_bytes(sample));
                low += 0.111 * (v - low);
                for (p, value) in power.iter_mut().zip([low, v - low, v - previous]) {
                    *p += value * value;
                }
                previous = v;
            }
            let level = power.map(|v| ((v / FRAME as f32).sqrt() + 75.).ln());
            if i >= history.len() {
                rises.push(std::array::from_fn(|j| {
                    let mean = history.iter().map(|row| row[j]).sum::<f32>() / 3.;
                    (level[j] - mean).clamp(0., 2.)
                }));
            }
            history[i % 3] = level;
        }
        Self(rises)
    }

    fn tempo(&self) -> Option<u32> {
        if self.0.len() != 2400 - 3 {
            return None;
        }
        let pulse = strongest(&self.0);
        let mut energy = power(&self.0, pulse);
        energy.sort_by(f64::total_cmp);
        // Random phases contribute roughly one per band. Require a
        // clear second band and two halves that agree independently.
        if energy[1] < 16. || energy.iter().sum::<f64>() < 72. {
            return None;
        }
        let (a, b) = self.0.split_at(self.0.len() / 2);
        for half in [a, b] {
            if score(half, pulse) < 32. || (strongest(half) - pulse).abs() > 1.5 {
                return None;
            }
        }
        // Eighth-note attacks may dominate. Fold them to the same
        // tempo range as the playlist's ordinary beat detector.
        Some((if pulse > 200. { pulse / 2. } else { pulse }).round() as u32)
    }
}

fn power(rises: &[Rise], pulse: f64) -> [f64; 3] {
    let (sin, cos) = (pulse * TAU / 6000.).sin_cos();
    let (mut x, mut y) = (1., 0.);
    let (mut re, mut im, mut energy) = ([0.; 3], [0.; 3], [1.; 3]);
    for row in rises {
        for j in 0..3 {
            let w = f64::from(row[j]);
            re[j] += x * w;
            im[j] += y * w;
            energy[j] += w * w;
        }
        (x, y) = (x * cos - y * sin, x * sin + y * cos);
    }
    std::array::from_fn(|j| (re[j] * re[j] + im[j] * im[j]) / energy[j])
}

fn score(rises: &[Rise], pulse: f64) -> f64 {
    power(rises, pulse).iter().sum()
}

fn strongest(rises: &[Rise]) -> f64 {
    let search = |p: f64| (p, score(rises, p));
    let stronger = |a: &(f64, f64), b: &(f64, f64)| a.1.total_cmp(&b.1);
    let coarse = (60..=400)
        .map(f64::from)
        .map(search)
        .max_by(stronger)
        .unwrap()
        .0;
    (-5..=5)
        .map(|step| (coarse + f64::from(step) / 10.).clamp(60., 400.))
        .map(search)
        .max_by(stronger)
        .unwrap()
        .0
}
