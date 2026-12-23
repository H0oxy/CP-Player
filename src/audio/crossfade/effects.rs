//! Short returns from the outgoing song only, after its EQ, gain and filters.
use super::RATE;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Effect {
    ReverbMid,
    ReverbCut,
    ReverbFade,
    DelayHalfCut,
    DelayThreeQuarterCut,
    EchoHalfCut,
    EchoHalfFade,
    EchoThreeQuarterCut,
    EchoThreeQuarterFade,
    EchoOneCut,
    EchoOneFade,
}

impl Effect {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::ReverbMid => "reverb_mid",
            Self::ReverbCut => "reverb_cut",
            Self::ReverbFade => "reverb_fade",
            Self::DelayHalfCut => "delay_half_cut",
            Self::DelayThreeQuarterCut => "delay_three_quarter_cut",
            Self::EchoHalfCut => "echo_half_cut",
            Self::EchoHalfFade => "echo_half_fade",
            Self::EchoThreeQuarterCut => "echo_three_quarter_cut",
            Self::EchoThreeQuarterFade => "echo_three_quarter_fade",
            Self::EchoOneCut => "echo_one_cut",
            Self::EchoOneFade => "echo_one_fade",
        }
    }
}

type Stereo = [f32; 2];

#[derive(Clone)]
struct Line {
    ring: Box<[Stereo]>,
    at: usize,
    low: Stereo,
}

impl Line {
    fn new(frames: usize) -> Self {
        Self {
            ring: vec![[0.; 2]; frames].into_boxed_slice(),
            at: 0,
            low: [0.; 2],
        }
    }

    fn write(&mut self, frame: Stereo) {
        self.ring[self.at] = frame;
        self.at += 1;
        if self.at == self.ring.len() {
            self.at = 0;
        }
    }

    // Soften each trip through the feedback path. Flush inaudible residuals
    // before the one-pole state reaches the subnormal range during silence.
    fn damped(&mut self) -> Stereo {
        for (low, sample) in self.low.iter_mut().zip(self.ring[self.at]) {
            *low += 0.55 * (sample - *low);
            if low.abs() < 1e-20 {
                *low = 0.;
            }
        }
        self.low
    }
}

// Different path lengths (29–41 ms at 44.1 kHz) break up distinct repeats.
const ROOM: [usize; 4] = [1277, 1429, 1613, 1811];

#[derive(Clone)]
enum Return {
    Delay(Line),
    Echo(Line),
    Reverb([Line; 4]),
}

impl Return {
    fn step(&mut self, dry: Stereo) -> Stereo {
        match self {
            Self::Delay(line) => {
                let tap = line.ring[line.at];
                line.write(dry);
                tap
            }
            Self::Echo(line) => {
                let tap = line.ring[line.at];
                let feedback = line.damped();
                line.write(std::array::from_fn(|c| 0.68 * dry[c] + 0.32 * feedback[c]));
                tap
            }
            Self::Reverb(lines) => {
                let taps = lines.each_mut().map(Line::damped);
                let mean: Stereo =
                    std::array::from_fn(|c| taps.iter().map(|t| t[c]).sum::<f32>() * 0.25);
                // Reflect the four paths about their mean independently in
                // each channel. Absolute row sum is 2. Reserve that headroom
                // in the send, so 0.48 + 2 * 0.26 never exceeds unity.
                for (line, tap) in lines.iter_mut().zip(taps) {
                    line.write(std::array::from_fn(|c| {
                        0.48 * dry[c] + 0.26 * (2. * mean[c] - tap[c])
                    }));
                }
                mean
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct Processor {
    pub(super) effect: Effect,
    path: Return,
    wet: f32,
    start: usize,
    end: usize,
    last: usize,
    attack: f32,
    release: f32,
}

fn smooth(t: f32) -> f32 {
    let t = t.min(1.);
    t * t * (3. - 2. * t)
}

impl Processor {
    // Build the rings off the audio thread. An unknown beat is allowed only
    // in the room. A delay needs space for a full reply, an echo for two.
    pub(super) fn new(effect: Effect, frames: usize, beat_frames: usize) -> Option<Self> {
        use Effect::*;
        if frames < RATE / 2 {
            return None;
        }
        let quarters = match effect {
            DelayHalfCut | EchoHalfCut | EchoHalfFade => 2,
            DelayThreeQuarterCut | EchoThreeQuarterCut | EchoThreeQuarterFade => 3,
            EchoOneCut | EchoOneFade => 4,
            ReverbMid | ReverbFade | ReverbCut => 0,
        };
        let (path, warm, wet) = if quarters == 0 {
            (Return::Reverb(ROOM.map(Line::new)), ROOM[3], 0.19)
        } else {
            if !(RATE / 6..=2 * RATE).contains(&beat_frames) {
                return None;
            }
            let delay = (beat_frames * quarters + 2) / 4;
            let single = matches!(effect, DelayHalfCut | DelayThreeQuarterCut);
            if frames < delay * (if single { 2 } else { 3 }) + RATE / 10 {
                return None;
            }
            let line = Line::new(delay);
            if single {
                (Return::Delay(line), delay, 0.14)
            } else {
                (Return::Echo(line), delay, 0.18)
            }
        };
        let last = frames - 1;
        let (end, release) = match effect {
            ReverbMid => (last / 2, last / 5),
            ReverbFade | EchoHalfFade | EchoThreeQuarterFade | EchoOneFade => (last, last / 3),
            _ => (last, RATE / 40),
        };
        Some(Self {
            effect,
            path,
            wet,
            start: warm.max(frames / 10),
            end,
            last,
            attack: (frames as f32 * 0.12).recip(),
            release: (release as f32).recip(),
        })
    }

    // Let the dry section run until shortly before a measured release.
    // The lines still receive the original input during this warm-up.
    pub(super) fn focus(&mut self, frame: usize) {
        let rise = (1. / self.attack).ceil() as usize;
        self.start = self.start.max(frame.saturating_sub(rise + RATE / 3));
    }

    fn amount(&self, index: usize) -> f32 {
        let rise = index.saturating_sub(self.start) as f32 * self.attack;
        let fall = self.end.saturating_sub(index) as f32 * self.release;
        self.wet * smooth(rise.min(fall))
    }

    // Zero-based frame index within the overlap. No tail enters the next
    // track. Keep the final de-click even when the preset calls for a cut.
    pub(super) fn apply(&mut self, mut dry: Stereo, index: usize) -> Stereo {
        if index >= self.last {
            return [0.; 2];
        }
        if index < self.end {
            let tap = self.path.step(dry);
            let wet = self.amount(index);
            for (sample, delayed) in dry.iter_mut().zip(tap) {
                *sample += wet * (delayed - *sample);
            }
        }
        const GUARD: usize = RATE * 12 / 1000;
        let remaining = self.last - index;
        if remaining < GUARD {
            let gain = smooth(remaining as f32 / GUARD as f32);
            dry = dry.map(|sample| sample * gain);
        }
        dry
    }
}

#[cfg(test)]
mod tests;
