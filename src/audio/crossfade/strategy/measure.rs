//! Short stereo measurements of the exact PCM that will overlap.
//! Keep bass, midrange and top-end energy separate. The centre is a
//! collision warning for a lead part, never proof that it is a voice.
use super::{FRAME, RATE};

pub(super) const STEP: usize = RATE / 20;

#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Energy {
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    centre: f32,
}

impl Energy {
    pub fn power(&self) -> f32 {
        self.low + self.mid + self.high
    }

    pub fn bass(&self) -> f32 {
        self.low / self.power().max(1.)
    }

    pub fn brightness(&self) -> f32 {
        self.high / self.power().max(1.)
    }

    pub fn foreground(&self) -> bool {
        self.centre > 0.79 * self.mid && self.mid > 0.25 * self.power() && self.mid > 120. * 120.
    }

    pub fn average(blocks: &[Self]) -> Self {
        Self::mean_blocks(blocks.iter().copied())
    }

    pub(super) fn mean_blocks(blocks: impl ExactSizeIterator<Item = Self>) -> Self {
        let n = blocks.len().max(1) as f32;
        let mut sum = Self::default();
        for b in blocks {
            sum.low += b.low;
            sum.mid += b.mid;
            sum.high += b.high;
            sum.centre += b.centre;
        }
        sum.scaled(n)
    }

    pub(super) fn mean(self, frames: usize) -> Self {
        self.scaled((frames * 2) as f32)
    }

    fn scaled(self, n: f32) -> Self {
        Self {
            low: self.low / n,
            mid: self.mid / n,
            high: self.high / n,
            centre: self.centre / n,
        }
    }
}

#[derive(Default)]
pub(super) struct Bands {
    low: [f32; 2],
    top: [f32; 2],
}

impl Bands {
    pub(super) fn accumulate(&mut self, frame: [f32; 2], energy: &mut Energy) {
        let mut centre = 0.;
        for (ch, x) in frame.into_iter().enumerate() {
            // Match the two one-pole crossovers used at playback.
            self.low[ch] += 0.021145 * (x - self.low[ch]);
            self.top[ch] += 0.3478 * (x - self.top[ch]);
            let mid = self.top[ch] - self.low[ch];
            energy.low += self.low[ch].powi(2);
            energy.mid += mid * mid;
            energy.high += (x - self.top[ch]).powi(2);
            centre += mid;
        }
        energy.centre += 0.5 * centre * centre;
    }
}

pub(super) struct Passage {
    pub blocks: Vec<Energy>,
    pub first: Energy,
    pub last: Energy,
    pub total: Energy,
    pub foreground: f32,
}

impl Passage {
    pub fn new(pcm: &[u8]) -> Self {
        let mut meter = Bands::default();
        let blocks: Vec<_> = pcm
            .as_chunks::<FRAME>()
            .0
            .chunks(STEP)
            .map(|samples| {
                let mut energy = Energy::default();
                for &[a, b, c, d] in samples {
                    let frame = [i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])];
                    meter.accumulate(frame.map(f32::from), &mut energy);
                }
                energy.mean(samples.len())
            })
            .collect();
        Self::from_blocks(blocks)
    }

    pub fn from_blocks(blocks: Vec<Energy>) -> Self {
        let width = (blocks.len() / 3).clamp(1, 40);
        let first = Energy::average(&blocks[..width]);
        let last = Energy::average(&blocks[blocks.len() - width..]);
        let total = Energy::average(&blocks);
        let foreground =
            blocks.iter().filter(|b| b.foreground()).count() as f32 / blocks.len() as f32;
        Self {
            blocks,
            first,
            last,
            total,
            foreground,
        }
    }

    pub fn change(&self) -> f32 {
        ratio(self.last.power(), self.first.power())
    }

    pub fn local(&self, i: usize) -> Energy {
        Energy::average(&self.blocks[i.saturating_sub(3)..(i + 4).min(self.blocks.len())])
    }
}

pub(super) fn ratio(a: f32, b: f32) -> f32 {
    (a / b.max(1.)).sqrt()
}
