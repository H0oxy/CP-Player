//! Streaming estimate for a track which has no completed EBU analysis yet.
//! The player owns one LiveGain per queue entry, also across seeks and retries.
use super::{Arc, FRAME, Mutex, RATE, VecDeque, loudness_gain};

#[derive(Clone, Default)]
pub struct LiveGain(pub(super) Arc<Mutex<Level>>);

const HOP: usize = RATE / 10;
const CEILING: f64 = 29_196.; // -1 dBFS sample peak on signed 16-bit PCM

// Two biquads for ITU-R BS.1770 K-weighting at 44.1 kHz. Only the meter
// sees the filtered signal. Coefficients do not apply at other sample rates.
#[derive(Clone, Default)]
pub(super) struct Meter {
    shelf: [f64; 2],
    high_pass: [f64; 2],
}

impl Meter {
    pub(super) fn energy(&mut self, pcm: i16) -> f64 {
        let x = f64::from(pcm) / 32768.;
        let y = self.shelf[0] + 1.530841230050348 * x;
        self.shelf[0] = self.shelf[1] - 2.65097999515473 * x + 1.66365511325602 * y;
        self.shelf[1] = 1.169079079921587 * x - 0.712595428073225 * y;
        let z = y + self.high_pass[0];
        self.high_pass[0] = self.high_pass[1] - 2. * y + 1.989169673629796 * z;
        self.high_pass[1] = y - 0.989199035787039 * z;
        z * z
    }
}

#[derive(Clone)]
pub(super) struct Level {
    meters: [Meter; 2],
    energy: f64,
    frames: usize,
    peak: f64,
    window: [f64; 4],
    blocks: usize,
    mean: f64,
    gain: f64,
    target: f64,
    limit: f64,
    no_boost_blocks: usize,
}

impl Default for Level {
    fn default() -> Self {
        Self {
            meters: Default::default(),
            energy: 0.,
            frames: 0,
            peak: 0.,
            window: [0.; 4],
            blocks: 0,
            mean: 0.,
            gain: 1.,
            target: 1.,
            limit: 4.,
            no_boost_blocks: 0,
        }
    }
}

impl Level {
    // A detected lead follows a quieter backing. Keep measuring both,
    // but do not turn up the backing just before the first word. After
    // two seconds of context the usual slow gain return takes over.
    pub(super) fn protect_lead(&mut self, overlap: usize) {
        if self.blocks == 0 && self.frames == 0 {
            self.no_boost_blocks = (overlap + 2 * RATE).div_ceil(HOP);
        }
    }

    // Attenuate a loud opening from at most 10 ms of already queued PCM.
    // Never wait for more bytes or boost a quiet intro on such a short sample.
    pub(super) fn prime(&mut self, pcm: &VecDeque<u8>) {
        if self.blocks != 0 || self.frames != 0 || self.gain != 1. {
            return;
        }
        let n = (pcm.len() / FRAME).min(RATE / 100);
        if n < RATE / 200 {
            return;
        }
        let mut meters = [Meter::default(), Meter::default()];
        let mut bytes = pcm.iter().copied();
        let mut energy = 0.;
        for _ in 0..n {
            for meter in &mut meters {
                let sample = i16::from_le_bytes([bytes.next().unwrap(), bytes.next().unwrap()]);
                energy += meter.energy(sample);
            }
        }
        if energy > 0. {
            let lufs = -0.691 + 10. * (energy / n as f64).log10();
            let attenuation = loudness_gain(lufs, 0.).min(0.);
            self.gain = 10_f64.powf(attenuation / 20.);
            self.target = self.gain;
        }
    }

    fn update(&mut self) {
        let power = self.energy / HOP as f64;
        self.frames = 0;
        self.energy = 0.;
        // Freeze during fades, pauses and low noise. Use a stronger absolute
        // gate than offline analysis to avoid raising room noise on startup.
        if power < 0.00002 || power < self.mean * 0.1 {
            self.target = self.gain;
            self.meters = Default::default();
            return;
        }
        self.window[self.blocks % 4] = power;
        self.blocks += 1;
        let block = self.window.iter().sum::<f64>() / self.blocks.min(4) as f64;
        self.mean += (block - self.mean) / self.blocks.min(150) as f64;
        let lufs = -0.691 + 10. * self.mean.log10();
        let peak_db = 20. * (self.peak / 32768.).log10();
        self.target = 10_f64.powf(loudness_gain(lufs, peak_db) / 20.);
    }

    pub(super) fn apply(&mut self, frame: [i16; 2]) -> [i16; 2] {
        let peak = f64::from(frame[0].unsigned_abs().max(frame[1].unsigned_abs()));
        self.peak = self.peak.max(peak);
        self.energy += self.meters[0].energy(frame[0]) + self.meters[1].energy(frame[1]);
        self.frames += 1;
        if self.frames == HOP {
            self.update();
            if self.no_boost_blocks > 0 {
                self.no_boost_blocks -= 1;
                self.target = self.target.min(1.);
            }
        }
        // Settle quickly on first play, then preserve musical dynamics by
        // turning up much more slowly than turning down.
        let ms = match (self.blocks <= 10, self.target < self.gain) {
            (true, true) => 40.,
            (true, false) => 120.,
            (false, true) => 250.,
            (false, false) => 3000.,
        };
        self.gain += (self.target - self.gain) * (1000. / RATE as f64) / ms;
        // Stereo-linked peak guard with instant attack and gradual recovery.
        self.limit = (self.limit * (1. + 1. / RATE as f64)).min(4.);
        if peak * self.limit > CEILING {
            self.limit = CEILING / peak;
        }
        let scale = self.gain.min(self.limit);
        frame.map(|v| (f64::from(v) * scale).round() as i16)
    }
}

#[cfg(test)]
mod tests;
