//! Measure already decoded PCM once per transition. No catalogue BPM, disk
//! scans, tempo stretching or work on the audio thread.
use super::{FRAME, RATE};
use serde_json::{Value, json};

const HOP: usize = RATE / 100; // 10 ms

struct Rhythm {
    beat: f64,
    phase: f64,
}

impl Rhythm {
    fn bpm(&self) -> u32 {
        (6000. / self.beat).round() as u32
    }
}

pub(crate) fn bpm(levels: &[f32]) -> Option<u32> {
    rhythm(levels).as_ref().map(Rhythm::bpm)
}

fn rhythm(rms: &[f32]) -> Option<Rhythm> {
    // Match the pattern of attacks, not the waveform (which follows pitch).
    // Only use a tempo if at least four attacks support it.
    let mut last = 0.;
    let onset: Vec<_> = rms
        .iter()
        .map(|&level| {
            let rise = (level - last * 1.15_f32).max(0.);
            last = level;
            rise
        })
        .collect();
    let power = onset.iter().map(|x| x * x).sum::<f32>();
    if power < 1. {
        return None;
    }
    let mut best = 0.48 * power;
    let mut beat = 0;
    // A real beat can straddle two bins (e.g. 126 BPM = 476.2 ms).
    // Keep neighboring evidence instead of preferring the half-tempo peak.
    for lag in 30..=100.min(onset.len().saturating_sub(1) / 3) {
        let score = onset
            .iter()
            .zip(onset[lag - 1..].windows(3))
            .map(|(x, y)| x * y[1].max(0.65 * y[0].max(y[2])))
            .sum::<f32>();
        let half_tempo = beat != 0 && lag.abs_diff(beat * 2) <= 2;
        if score > best * if half_tempo { 1.2 } else { 1. } {
            best = score;
            beat = lag;
        }
    }
    if beat == 0 {
        return None;
    }
    // Refine to a millisecond to avoid accumulating a whole beat of error
    // over a long overlap. Only count one supporting transient per beat.
    let mut best = 0.;
    let mut choice = None;
    for step in -5..=5 {
        let period = beat as f64 + f64::from(step) * 0.1;
        let mut weights = [0f32; 102];
        for (i, &x) in onset.iter().enumerate() {
            let pos = i as f64 % period;
            let j = pos as usize;
            let fract = pos.fract() as f32;
            weights[j] += x * (1. - fract);
            weights[if (j + 1) as f64 >= period { 0 } else { j + 1 }] += x * fract;
        }
        let (phase, &weight) = weights
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))?;
        if weight <= best {
            continue;
        }
        let hits = (0..onset.len())
            .map(|i| (phase as f64 + i as f64 * period).round() as usize)
            .take_while(|i| *i < onset.len())
            .filter(|i| {
                onset[i.saturating_sub(1)..(*i + 2).min(onset.len())]
                    .iter()
                    .any(|x| *x >= weight * 0.04)
            })
            .count();
        if hits >= 4 {
            best = weight;
            choice = Some(Rhythm {
                beat: period,
                phase: phase as f64,
            });
        }
    }
    choice
}

struct Edge {
    levels: Vec<f32>,
    quiet: usize,
    rms: f32,
}

impl Edge {
    fn new(pcm: &[u8], head: bool) -> Option<Self> {
        let mut levels: Vec<f32> = pcm
            .as_chunks::<{ HOP * FRAME }>()
            .0
            .iter()
            .map(|hop| {
                let energy = hop
                    .as_chunks::<FRAME>()
                    .0
                    .iter()
                    .step_by(4)
                    .map(|f| {
                        let left = i16::from_le_bytes([f[0], f[1]]) as f32;
                        let right = i16::from_le_bytes([f[2], f[3]]) as f32;
                        left * left + right * right
                    })
                    .sum::<f32>();
                (energy / (2 * HOP.div_ceil(4)) as f32).sqrt()
            })
            .collect();
        // Keep 40 ms on each edge. Only trim sustained near-silence,
        // never the quietest part of an otherwise audible recording.
        let audible = |v: &f32| *v >= 18.;
        let quiet = if head {
            levels.iter().position(audible)?
        } else {
            levels.iter().rev().position(audible)?
        };
        let quiet = if quiet >= 15 { quiet - 4 } else { 0 };
        if head {
            levels.drain(..quiet);
        } else {
            levels.truncate(levels.len() - quiet);
        }
        let rms = (levels.iter().map(|x| x * x).sum::<f32>() / levels.len() as f32).sqrt();
        Some(Self {
            levels,
            quiet: quiet * HOP,
            rms,
        })
    }
}

pub(crate) struct Plan {
    pub(super) frames: usize,
    pub(super) trailing: usize,
    pub(super) leading: usize,
    pub(super) curve: Vec<[f32; 4]>,
    pub(crate) info: Value,
}

fn waveform(signal: &[f32], peak: f32) -> Vec<f32> {
    (0..64)
        .map(|i| {
            let start = signal.len() * i / 64;
            let end = (signal.len() * (i + 1) / 64).max(start + 1);
            let max = signal[start..end].iter().copied().fold(0., f32::max);
            (1000. * max / peak).round() / 1000.
        })
        .collect()
}

impl Plan {
    pub(super) fn new(tail: &[u8], head: &[u8], max: usize, settings: &Value) -> Option<Self> {
        let old = Edge::new(tail, false)?;
        let new = Edge::new(head, true)?;
        // Keep a small reserve for device callbacks during preparation and
        // the next decoder read. Never fade away the only available audio.
        let available = (tail.len() / FRAME - old.quiet).min(head.len() / FRAME - new.quiet);
        let mut frames = max.min(available.saturating_sub(RATE / 10));
        let beats = (rhythm(&old.levels), rhythm(&new.levels));
        let mut matched = false;
        if settings["crossfade_beat"] != false
            && let (Some(a), Some(b)) = (&beats.0, &beats.1)
        {
            let drift = (a.beat - b.beat).abs() / a.beat;
            if drift <= 0.04 {
                // Align near the middle where both attacks are audible.
                // Limit predicted drift to 50 ms either side of the swap.
                if drift > 0.01 {
                    frames = frames.min((0.1 * RATE as f64 / drift) as usize);
                }
                let center = frames as f64 / (2 * HOP) as f64;
                let attack = b.phase + ((center - b.phase) / b.beat).round() * b.beat;
                let start = (tail.len() / FRAME - old.quiet - frames) as f64 / HOP as f64;
                let shift = (a.phase - start - attack).rem_euclid(a.beat);
                let delay = if a.beat - shift < 1. {
                    0
                } else {
                    (shift * HOP as f64).round() as usize
                };
                if delay < frames / 2 {
                    frames -= delay;
                    matched = true;
                }
            } else {
                // Avoid a long double beat when the pulses will drift apart.
                frames = (frames / 2).min(2 * RATE);
            }
        }
        if frames < RATE / 3 {
            return None;
        }
        // A louder entrance comes up more gradually. Interpolate these
        // gains per sample, with complementary bass through the midpoint.
        let mode = settings["crossfade_curve"]
            .as_str()
            .filter(|s| matches!(*s, "fade" | "rise" | "linear"))
            .unwrap_or("auto");
        let bias = if mode == "auto" {
            0.17 * (old.rms - new.rms) / (old.rms + new.rms)
        } else {
            0.
        };
        let bass = settings["crossfade_bass"] != false;
        let pivot = 0.5 - bias * 0.7;
        let count = frames.div_ceil(HOP);
        let curve = (0..=count)
            .map(|i| {
                let t = i as f32 / count as f32;
                let phase = (t + 4. * bias * t * (1. - t)) * std::f32::consts::FRAC_PI_2;
                let (incoming, outgoing) = match mode {
                    "linear" => (t, 1. - t),
                    "fade" => (phase.sin(), 1. - t),
                    "rise" => (1. - (1. - t).powi(2), phase.cos()),
                    _ => phase.sin_cos(),
                };
                if !bass {
                    return [outgoing, incoming, 0., 0.];
                }
                let x = ((t - pivot + 0.2) * 2.5).clamp(0., 1.);
                let low = x * x * (3. - 2. * x);
                [
                    outgoing,
                    incoming,
                    (outgoing - (1. - low)).max(0.),
                    (incoming - low).max(0.),
                ]
            })
            .collect();
        let outgoing = &old.levels[old.levels.len() - frames / HOP..];
        let incoming = &new.levels[..frames / HOP];
        let peak = outgoing.iter().chain(incoming).copied().fold(1., f32::max);
        let info = json!({
            "outgoing":waveform(outgoing,peak), "incoming":waveform(incoming,peak),
            "bpm_out":beats.0.as_ref().map(Rhythm::bpm), "bpm_in":beats.1.as_ref().map(Rhythm::bpm),
            "matched":matched, "curve":mode, "bass":bass, "bias":bias, "pivot":pivot,
            "intro":new.quiet as f64/RATE as f64
        });
        Some(Self {
            frames,
            trailing: old.quiet,
            leading: new.quiet,
            curve,
            info,
        })
    }

    pub(super) fn target(&self) -> usize {
        self.frames + self.trailing
    }

    pub(crate) fn offset(&self) -> f64 {
        self.leading as f64 / RATE as f64
    }
}
