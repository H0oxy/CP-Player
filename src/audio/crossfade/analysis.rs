//! Measure already decoded PCM once per transition, off the audio thread.
use super::{FRAME, RATE};
use serde_json::{Value, json};

mod levels;
mod phrase;
pub(crate) mod preview;
mod pulse;

const HOP: usize = RATE / 100; // 10 ms

struct Rhythm {
    beat: f64,
    hits: Vec<usize>,
    accents: Vec<f32>,
}

// Ratios are the same for BPM and for the interval between beats. A
// half-time beat can line up with every other beat on the faster side.
const MAX_DRIFT: f64 = 0.04;

fn tempo_distance(a: f64, b: f64) -> f64 {
    let (lo, hi) = (a.min(b), a.max(b));
    (hi - lo).min((hi * 0.5 - lo).abs()) / lo
}

fn can_retime(a: f64, b: f64) -> bool {
    a.max(b) / a.min(b) <= 1.08
}

fn edge_rhythm(levels: &[f32], bass: &[f32], treble: &[f32]) -> Option<Rhythm> {
    rhythm(levels)
        .or_else(|| rhythm(bass))
        .or_else(|| pulse::detect(levels, bass, treble))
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
        // At 174 BPM the alternating 34/35-hop intervals can correlate
        // better at 69 hops, even with clear kicks on every beat.
        let half_tempo = beat != 0 && lag.abs_diff(beat * 2) <= 2;
        if score > best * if half_tempo { 1.32 } else { 1. } {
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
        // Compare with the mean support per beat. Using a fraction of
        // the sum would reject even identical hits after 25 beats.
        let min_hit = 0.4 * weight / (onset.len() as f64 / period) as f32;
        let hits: Vec<_> = (0..onset.len())
            .map(|i| (phase as f64 + i as f64 * period).round() as usize)
            .take_while(|i| *i < onset.len())
            .filter_map(|i| {
                (i.saturating_sub(1)..(i + 2).min(onset.len()))
                    .max_by(|&a, &b| onset[a].total_cmp(&onset[b]))
                    .filter(|&j| onset[j] >= min_hit)
            })
            .collect();
        if hits.len() >= 4 {
            best = weight;
            let peak = hits.iter().map(|&i| onset[i]).fold(1., f32::max);
            let accents = hits.iter().map(|&i| onset[i] / peak).collect();
            choice = Some(Rhythm {
                beat: period,
                hits,
                accents,
            });
        }
    }
    choice
}

struct Edge<'a> {
    pcm: &'a [[u8; FRAME]],
    levels: Vec<f32>,
    bass: Vec<f32>,
    treble: Vec<f32>,
    quiet: usize,
}

impl<'a> Edge<'a> {
    fn new(pcm: &'a [u8], head: bool, max: usize) -> Option<Self> {
        // Anchor outgoing blocks at EOF even when the device consumed
        // a fraction of a block before the snapshot.
        let pcm = if head {
            pcm
        } else {
            &pcm[pcm.len() % (HOP * FRAME)..]
        };
        let mut low = [0f32; 2];
        let mut treble = Vec::with_capacity(pcm.len() / (HOP * FRAME));
        let (mut levels, mut bass): (Vec<f32>, Vec<f32>) = pcm
            .as_chunks::<{ HOP * FRAME }>()
            .0
            .iter()
            .map(|hop| {
                let mut bass = 0.;
                let mut high = 0.;
                let energy = hop
                    .as_chunks::<FRAME>()
                    .0
                    .chunks_exact(4)
                    .map(|samples| {
                        let (f, adjacent) = (&samples[0], &samples[1]);
                        let left = i16::from_le_bytes([f[0], f[1]]) as f32;
                        let right = i16::from_le_bytes([f[2], f[3]]) as f32;
                        // Differences at 44.1 kHz preserve percussion above
                        // the decimated level meter, even in wide stereo.
                        high += (left - i16::from_le_bytes([adjacent[0], adjacent[1]]) as f32)
                            .powi(2)
                            + (right - i16::from_le_bytes([adjacent[2], adjacent[3]]) as f32)
                                .powi(2);
                        low[0] += 0.082 * (left - low[0]);
                        low[1] += 0.082 * (right - low[1]);
                        bass += low[0] * low[0] + low[1] * low[1];
                        left * left + right * right
                    })
                    .sum::<f32>();
                let rms = |power: f32| (power / (2 * (HOP / 4)) as f32).sqrt();
                treble.push(rms(high));
                (rms(energy), rms(bass))
            })
            .unzip();
        // Keep 40 ms on each edge. Only trim sustained near-silence,
        // never the quietest part of an otherwise audible recording.
        let audible = |v: &f32| *v >= 18.;
        let quiet = if head {
            levels.iter().position(audible)?
        } else {
            levels.iter().rev().position(audible)?
        };
        let mut quiet = if quiet >= 15 { quiet - 4 } else { 0 };
        if max >= 2 * RATE {
            quiet = quiet
                .max(faded_edge(&levels, head))
                .max(soft_edge(&levels, head, max));
        }
        for signal in [&mut levels, &mut bass, &mut treble] {
            if head {
                signal.drain(..quiet);
            } else {
                signal.truncate(signal.len() - quiet);
            }
        }
        // Keep the frame grid identical to the measured hops on both sides.
        let start = if head { quiet * HOP } else { 0 };
        Some(Self {
            pcm: &pcm.as_chunks::<FRAME>().0[start..start + levels.len() * HOP],
            levels,
            bass,
            treble,
            quiet: quiet * HOP,
        })
    }

    fn rhythm(&self) -> Option<Rhythm> {
        edge_rhythm(&self.levels, &self.bass, &self.treble)
    }

    // Refine only the chosen anchor. Require a clear, fast rise above the
    // preceding hop in either channel. A lone click or a swell is ambiguous.
    fn attack(&self, hop: usize) -> Option<usize> {
        let start = hop * HOP;
        let level = |f: &[u8; FRAME]| {
            let left = i16::from_le_bytes([f[0], f[1]]).unsigned_abs();
            let right = i16::from_le_bytes([f[2], f[3]]).unsigned_abs();
            u32::from(left.max(right))
        };
        let before = &self.pcm[start.checked_sub(HOP)?..start];
        let block = &self.pcm[start..start + HOP];
        let floor = before.iter().map(level).max()?.max(128);
        let peak = block.iter().map(level).max()?;
        if peak < 3 * floor {
            return None;
        }
        let gate = (peak / 4).max(3 * floor / 2);
        let offset = block.iter().position(|f| level(f) >= gate)?;
        let at = start + offset;
        let rise = self.pcm.get(at..at + RATE / 1000)?;
        let strong = rise.iter().filter(|f| level(f) * 4 >= 3 * peak).count();
        (strong >= 10).then_some(offset)
    }
}

// Find the shoulder of a long fade, even in beatless music. Work inward
// from the edge so a breakdown followed by a loud final bar is preserved.
fn faded_edge(levels: &[f32], head: bool) -> usize {
    const WINDOW: usize = 25; // 250 ms
    let count = levels.len() / WINDOW;
    if count < 20 {
        return 0;
    }
    let windows: Vec<_> = (0..count)
        .map(|i| {
            let at = if head {
                i * WINDOW
            } else {
                levels.len() - (i + 1) * WINDOW
            };
            levels[at..at + WINDOW].iter().sum::<f32>() / WINDOW as f32
        })
        .collect();
    let mut ranked = windows.clone();
    // At least two seconds must support the reference. An isolated
    // transient or a consistently quiet recording is not a fade.
    let reference = *ranked
        .select_nth_unstable_by((count * 4 / 5).min(count - 8), f32::total_cmp)
        .1;
    if reference < 80. || windows[..3].iter().sum::<f32>() > 3. * 0.32 * reference {
        return 0;
    }
    let weak = windows
        .iter()
        .take_while(|&&v| v < 0.64 * reference)
        .count();
    if weak < 9 {
        return 0;
    }
    // A quieter arrangement can continue at a steady level for many
    // bars. Keep it, trimming only any actual fade beyond that plateau.
    let active = windows[..weak]
        .iter()
        .position(|&x| x >= 0.18 * reference)
        .unwrap_or(weak);
    let span = (weak - active) / 3;
    if span >= 4 {
        let outer = windows[active..active + span].iter().sum::<f32>();
        let inner = windows[weak - span..weak].iter().sum::<f32>();
        let step = windows[weak - 2..weak].iter().sum::<f32>() < reference * 0.8;
        if head && outer >= 0.82 * inner {
            // Leave several seconds of a soft introduction under the
            // ending. Let the louder section arrive within the mix, but
            // never cut more than half of a sustained musical passage.
            return (weak.saturating_sub(16).min(active + (weak - active) / 2)) * WINDOW;
        }
        if !head && (outer >= 0.82 * inner || (step && outer >= 0.60 * inner)) {
            return active.saturating_sub(2) * WINDOW;
        }
    }
    // Keep an audible part of the swell/release in the blend. For a
    // sharp step down to room noise keep only a short safety margin.
    let keep = if windows[weak - 2] < reference * 0.16 {
        2
    } else if head {
        7
    } else {
        5
    };
    (weak - keep) * WINDOW
}

// A recording can have hiss, a long reverb or a very soft lead-in above
// the silence gate. Require a sustained level change and a rhythmic body.
// Only spend spare buffer, and protect the attack and the last note.
fn soft_edge(levels: &[f32], head: bool, max: usize) -> usize {
    let spare = levels.len().saturating_sub(max.div_ceil(HOP) + 10).min(300);
    if spare < 40 {
        return 0;
    }
    let mut ranked = levels.to_vec();
    let at = ranked.len() * 9 / 10;
    let reference = *ranked.select_nth_unstable_by(at, f32::total_cmp).1;
    let level = |i: usize| levels[if head { i } else { levels.len() - 1 - i }];
    let Some(cut) = (0..=spare).find(|&i| level(i) >= 0.23 * reference) else {
        return 0;
    };
    if cut < 40 || (0..cut).map(level).sum::<f32>() > 0.12 * reference * cut as f32 {
        return 0;
    }
    let body = if head {
        &levels[cut..]
    } else {
        &levels[..levels.len() - cut]
    };
    if (cut..cut + 75)
        .filter(|&i| level(i) >= 0.45 * reference)
        .count()
        < 12
        || rhythm(body).is_none()
    {
        return 0;
    }
    cut.saturating_sub(if head { 8 } else { 16 })
}

fn align(
    a: &Rhythm,
    b: &Rhythm,
    outgoing: &Edge<'_>,
    incoming: &Edge<'_>,
    frames: usize,
    fallback: usize,
) -> (usize, bool) {
    let tail = outgoing.levels.len();
    let drift = tempo_distance(a.beat, b.beat);
    if drift > MAX_DRIFT {
        return (fallback.min(frames), false);
    }

    // Keep predicted drift below 50 ms either side of the swap.
    let limit = if drift > 0.01 {
        frames.min((0.1 * RATE as f64 / drift) as usize)
    } else {
        frames
    };
    // To coincide, a measured hit X frames before EOF and one Y frames
    // after the intro need X + Y frames of overlap. Search as far as
    // the next bar when the accents justify waiting a little longer.
    let beat = (a.beat.min(b.beat) * HOP as f64).ceil() as usize;
    let mut best = (usize::MAX, frames, 0, 0);
    for &old in &a.hits {
        let x = (tail - old) * HOP;
        for &new in &b.hits {
            let y = new * HOP;
            let overlap = x + y;
            let delay = limit.saturating_sub(overlap);
            let off_center = x.abs_diff(y);
            if overlap >= limit + HOP
                || delay > 3 * beat
                || delay >= limit / 2
                || off_center > overlap / 2
            {
                continue;
            }
            // Matching a kick to a snare can sound off by a full beat.
            // Compare the entire sequence of accents around this anchor.
            let Some(mismatch) =
                accent_error(a, b, old, new, tail - overlap / HOP..tail, 0..overlap / HOP)
            else {
                continue;
            };
            let score = 2 * delay + off_center + (mismatch * 10. * beat as f32) as usize;
            best = best.min((score, overlap, old, new));
        }
    }
    let (score, overlap, old, new) = best;
    if score == usize::MAX {
        return (fallback.min(frames), false);
    }
    // A later outgoing hit is closer to EOF, a later incoming one needs
    // more overlap. Respect the original drift and buffer limits.
    let refined = match (outgoing.attack(old), incoming.attack(new)) {
        (Some(x), Some(y)) if overlap + y - x >= RATE / 3 => overlap + y - x,
        _ => overlap,
    };
    (refined.min(limit), true)
}

fn accent_error(
    a: &Rhythm,
    b: &Rhythm,
    old: usize,
    new: usize,
    outgoing: std::ops::Range<usize>,
    incoming: std::ops::Range<usize>,
) -> Option<f32> {
    let ratio = b.beat / a.beat;
    let ratio = if ratio > 1.5 {
        ratio * 0.5
    } else if ratio < 0.75 {
        ratio * 2.
    } else {
        ratio
    };
    let mut count = 0;
    let mut first = usize::MAX;
    let mut last = 0;
    let mut error = 0.;
    for (&at, &accent) in a.hits.iter().zip(&a.accents) {
        if !outgoing.contains(&at) {
            continue;
        }
        let near = new as f64 + (at as f64 - old as f64) * ratio;
        if near < incoming.start as f64 || near >= incoming.end as f64 {
            continue;
        }
        let index = b.hits.partition_point(|&i| (i as f64) < near - 2.);
        if b.hits
            .get(index)
            .is_some_and(|&i| incoming.contains(&i) && (i as f64 - near).abs() <= 2.)
        {
            count += 1;
            first = first.min(at);
            last = at;
            error += (accent - b.accents[index]).abs();
        }
    }
    // One coincidence is not a match. Count only attacks *inside*
    // this overlap and require support across its duration.
    (count >= 3 && last - first >= outgoing.len() / 3).then(|| error / count as f32)
}

pub(crate) struct Plan {
    pub(super) frames: usize,
    pub(super) trailing: usize,
    pub(super) leading: usize,
    pub(super) curve: Vec<[f32; 4]>,
    pub(super) sweep: Option<super::blend::Sweep>,
    pub(super) retimed: Option<(usize, std::collections::VecDeque<u8>)>,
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
    // Constant-power envelope with no trimming, waveform or beat analysis.
    pub(super) fn plain(frames: usize) -> Option<Self> {
        if frames < RATE / 20 {
            return None;
        }
        let curve = (0..=200)
            .map(|i| {
                let (incoming, outgoing) =
                    (progress(i as f32 / 200.) * std::f32::consts::FRAC_PI_2).sin_cos();
                [outgoing, incoming, 0., 0.]
            })
            .collect();
        Some(Self {
            frames,
            curve,
            sweep: None,
            retimed: None,
            trailing: 0,
            leading: 0,
            info: json!({"simple":true,"style":"plain","curve":"auto","bass":false,"intro":0.,"matched":false}),
        })
    }

    pub(super) fn new(tail: &[u8], head: &[u8], max: usize) -> Option<Self> {
        let old = Edge::new(tail, false, max)?;
        let new = Edge::new(head, true, max)?;
        // Keep a small reserve for device callbacks during preparation and
        // the next decoder read. Never fade away the only available audio.
        let available = (tail.len() / FRAME - old.quiet).min(head.len() / FRAME - new.quiet);
        let frames = max.min(available.saturating_sub(RATE / 10));
        let beats = (old.rhythm(), new.rhythm());
        if frames < RATE / 3 {
            return None;
        }
        let join = beats
            .1
            .as_ref()
            .and_then(|b| phrase::choose(&old, &new, beats.0.as_ref(), b, frames));
        // Dense, unrelated parts need a shorter handoff. Give a long
        // release or a rising intro extra time to develop.
        let n = (frames / HOP).min(800);
        let release = decline(&old.levels[old.levels.len() - n..], false);
        let rise = decline(&new.levels[..n], true);
        let fallback = ((5. + 4. * release.max(rise)) * RATE as f32) as usize;
        let (duration, matched) = if let Some(join) = &join {
            (join.frames, beats.0.is_some())
        } else if let (Some(a), Some(b)) = (&beats.0, &beats.1) {
            align(a, b, &old, &new, frames, fallback)
        } else {
            (frames.min(fallback), false)
        };
        let frames = if join.is_none() && !matched {
            levels::duration(&old.levels, &new.levels, duration, frames.min(9 * RATE))
        } else {
            duration
        };
        if frames < RATE / 3 {
            return None;
        }
        // A louder entrance comes up more gradually. Interpolate these
        // gains per sample, with complementary bass through the midpoint.
        let source = join.as_ref().map_or(frames, |j| j.source);
        let (cut, skip) = join.as_ref().map_or((0, 0), |j| (j.cut, j.skip));
        let end = old.levels.len() - cut;
        let outgoing = &old.levels[end - source / HOP..end];
        let incoming = &new.levels[skip..skip + frames / HOP];
        let trailing = old.quiet + cut * HOP;
        let leading = new.quiet + skip * HOP;
        let envelope = levels::Envelope::new(outgoing, incoming);
        let levels::Envelope {
            release,
            rise,
            bias,
        } = envelope;
        let mut pivot = 0.5 - bias * 0.7;
        let mut bass_width = 0.4;
        let blend = join.and_then(|j| j.blend);
        if let Some(blend) = &blend {
            // Complete the swap just before the new kick, not halfway
            // through its attack.
            bass_width = blend.width;
            pivot = blend.center - bass_width * 0.5;
        } else if let (Some(a), Some(b)) = (&beats.0, &beats.1) {
            // Trade low frequencies between adjacent kicks. With conflicting
            // tempos a short bass handoff avoids two kick patterns for seconds
            // while the upper parts of both tracks can still blend gently.
            let beat = (a.beat.min(b.beat) as f32 * HOP as f32) / frames as f32;
            if matched && beat <= 0.25 {
                let gap = b
                    .hits
                    .windows(2)
                    .filter(|pair| ((pair[1] - pair[0]) as f64 - b.beat).abs() <= 2.)
                    .map(|pair| ((pair[0] + pair[1]) * HOP) as f32 / (2. * frames as f32))
                    .filter(|&t| (0.32..=0.68).contains(&t))
                    .min_by(|x, y| (x - pivot).abs().total_cmp(&(y - pivot).abs()));
                if let Some(gap) = gap {
                    pivot = gap;
                    bass_width = beat * 0.8;
                }
            } else if tempo_distance(a.beat, b.beat) > MAX_DRIFT {
                bass_width = (0.65 * RATE as f32 / frames as f32).min(0.4);
            }
        }
        let count = frames.div_ceil(HOP);
        // A short filtered overlap can otherwise introduce a much louder
        // part in a fraction of a second. Spread large level differences
        // over the whole transition without chasing individual beats.
        let soften =
            |loud: &[f32], quiet: &[f32]| (2. - 4. * rms(quiet) / rms(loud).max(1.)).clamp(0., 0.6);
        let (old_start, old_end) = outgoing.split_at(outgoing.len() / 2);
        let (new_start, new_end) = incoming.split_at(incoming.len() / 2);
        let enter = soften(new_start, old_start);
        let leave = soften(old_end, new_end);
        let curve: Vec<_> = (0..=count)
            .map(|i| {
                let t = i as f32 / count as f32;
                let (incoming, outgoing) = if let Some(blend) = &blend {
                    let (input, output) = blend.gains(t);
                    let u = t * t * (3. - 2. * t);
                    (input * (1. - enter * (1. - u)), output * (1. - leave * u))
                } else {
                    envelope.gains(t)
                };
                let x = (0.5 + (t - pivot) / bass_width).clamp(0., 1.);
                let low = x * x * (3. - 2. * x);
                [
                    outgoing,
                    incoming,
                    (outgoing - (1. - low)).max(0.),
                    (incoming - low).max(0.),
                ]
            })
            .collect();
        let peak = outgoing.iter().chain(incoming).copied().fold(1., f32::max);
        let mut info = json!({
            "outgoing":waveform(outgoing,peak), "incoming":waveform(incoming,peak),
            "bpm_out":beats.0.as_ref().map(Rhythm::bpm), "bpm_in":beats.1.as_ref().map(Rhythm::bpm),
            "matched":matched, "curve":"auto", "bass":true, "bias":bias, "pivot":pivot,
            "bass_width":bass_width,
            "intro":leading as f64/RATE as f64, "outro":trailing as f64/RATE as f64
        });
        let sweep = blend.map(|b| b.prepare(&curve, &mut info));
        if sweep.is_none() {
            info["style"] = if release >= rise && release > 0.15 {
                "release"
            } else if rise > 0.15 {
                "swell"
            } else {
                "smooth"
            }
            .into();
        }
        let retimed = (source != frames).then(|| {
            info["tempo_ratio"] = json!(source as f64 / frames as f64);
            let pcm = &old.pcm[end * HOP - source..end * HOP];
            (source, super::stretch::stretch(pcm, frames))
        });
        Some(Self {
            frames,
            sweep,
            retimed,
            trailing,
            leading,
            curve,
            info,
        })
    }

    pub(super) fn record_envelope(&mut self) {
        if self.sweep.is_none() {
            let n = self.curve.len() - 1;
            let rows: Vec<_> = (0..=100.min(n))
                .map(|i| {
                    let [a, b, x, y] = self.curve[i * n / n.min(100)];
                    [a, b, a - x, b - y, 0., 0.]
                })
                .collect();
            self.info["envelope"] = json!(rows);
        }
    }

    pub(super) fn source_frames(&self) -> usize {
        self.retimed.as_ref().map_or(self.frames, |(n, _)| *n)
    }

    pub(super) fn target(&self) -> usize {
        self.source_frames() + self.trailing
    }

    pub(crate) fn offset(&self) -> f64 {
        self.leading as f64 / RATE as f64
    }
}

fn rms(levels: &[f32]) -> f32 {
    (levels.iter().map(|x| x * x).sum::<f32>() / levels.len() as f32).sqrt()
}

fn decline(levels: &[f32], head: bool) -> f32 {
    if levels.len() < 200 {
        return 0.;
    }
    let n = levels.len() / 3;
    let a = rms(&levels[..n]);
    let b = rms(&levels[levels.len() - n..]);
    let (body, edge) = if head { (b, a) } else { (a, b) };
    ((0.9 - edge / body.max(1.)) / 0.9).clamp(0., 1.)
}

// Spread the useful part of a constant-power fade across the interval.
// Round just the first and last 3% to keep the endpoints click-free.
fn progress(t: f32) -> f32 {
    let x = t.min(1. - t);
    let u = (x / 0.03).min(1.);
    let phase = (x + 0.65 * x * (1. - x) * (1. - 2. * x)) * u * (2. - u);
    if t < 0.5 { phase } else { 1. - phase }
}
