//! Measure already decoded PCM once per transition, off the audio thread.
use super::blend::{Blend, Style};
use super::{FRAME, RATE};
use serde_json::{Value, json};

pub(super) mod entrance;
mod lead;
mod levels;
mod phrase;
pub(super) mod pickup;
pub(crate) mod preview;
mod pulse;
pub(super) mod release;
mod structure;

const HOP: usize = RATE / 100; // 10 ms

#[derive(Clone)]
struct Rhythm {
    beat: f64,
    hits: Vec<usize>,
    accents: Vec<f32>,
}

// Ratios are the same for BPM and for the interval between beats. A
// half-time beat can line up with every other beat on the faster side.
// Keep uncorrected drift within 50 ms either side of the swap over at
// least four seconds. Otherwise a drifting half-time match can force a
// two-second transition even when both buffers are full.
const DRIFT_SECONDS: f64 = 0.1;
const MAX_DRIFT: f64 = DRIFT_SECONDS / 4.;

fn tempo_distance(a: f64, b: f64) -> f64 {
    let (lo, hi) = (a.min(b), a.max(b));
    (hi - lo).min((hi * 0.5 - lo).abs()) / lo
}

fn can_retime(a: f64, b: f64) -> bool {
    a.max(b) / a.min(b) <= 1.08
}

fn edge_rhythm(levels: &[f32], bass: &[f32], treble: &[f32]) -> Option<Rhythm> {
    pulse::detect(levels, bass, treble)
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
                    .as_chunks::<4>()
                    .0
                    .iter()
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
            let cut = faded_edge(&levels, head).max(soft_edge(&levels, head, max));
            // Look at the material we would throw away, independently of
            // the loud body. A steady but softer beat is still music.
            if cut > quiet {
                let part = if head {
                    quiet..cut
                } else {
                    levels.len() - cut..levels.len() - quiet
                };
                let section = &levels[part.clone()];
                let third = section.len() / 3;
                let outer = &section[..third];
                let inner = &section[section.len() - third..];
                let (outer, inner) = if head { (outer, inner) } else { (inner, outer) };
                // A slow swell can still carry a full rhythmic opening.
                // Keep it if the pulse survives an independent check.
                let threshold = if head && third >= 80 { 0.45 } else { 0.65 };
                if third < 40
                    || outer.iter().sum::<f32>() < threshold * inner.iter().sum::<f32>()
                    || edge_rhythm(section, &bass[part.clone()], &treble[part]).is_none()
                {
                    quiet = cut;
                }
            }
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
pub(super) fn faded_edge(levels: &[f32], head: bool) -> usize {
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
    // A quiet final phrase can return below the main section's gate.
    // On a long release, compare adjacent seconds from the outside in.
    // Preserve the last return plus half a second of its decay.
    if !head && weak >= 28 {
        let mean = |part: &[f32]| part.iter().sum::<f32>() * 0.25;
        for i in 0..=weak - 8 {
            let after = &windows[i..i + 4];
            let before = &windows[i + 4..i + 8];
            let level = mean(after);
            if level > 1.8 * mean(before)
                && level > (reference * 0.14).max(160.)
                && after.iter().filter(|&&v| v > 0.10 * reference).count() >= 3
            {
                let last = (0..=i)
                    .find(|&at| mean(&windows[at..at + 4]) >= 0.65 * level)
                    .unwrap_or(i);
                return last.saturating_sub(2) * WINDOW;
            }
        }
    }
    // A quieter arrangement can continue at a steady level for many
    // bars. Keep it, trimming only any actual fade beyond that plateau.
    let active = windows[..weak]
        .iter()
        .position(|&x| x >= (0.08 * reference).max(18.))
        .unwrap_or(weak);
    let span = (weak - active) / 3;
    if span >= 4 {
        let outer = windows[active..active + span].iter().sum::<f32>();
        let inner = windows[weak - span..weak].iter().sum::<f32>();
        let step = windows[weak - 2..weak].iter().sum::<f32>() < reference * 0.8;
        // A short, steady intro can lose its downbeat if we retain only
        // its last few seconds. Leave musical cuts to phrase matching.
        if outer >= 0.82 * inner || (!head && step && outer >= 0.60 * inner) {
            return active.saturating_sub(2) * WINDOW;
        }
    }
    // A long quiet coda can have its own fade. The last third then
    // looks much softer than the first, despite several bars holding a
    // steady level. Find six consecutive seconds within about 2.6 dB
    // and measure the release against that passage, not the chorus.
    if !head && weak >= 28 {
        let mean = |p: &[f32]| p.iter().sum::<f32>() * 0.25;
        for start in 0..=weak - 24 {
            let group = &windows[start..start + 24];
            let mut quietest = f32::INFINITY;
            let mut loudest = 0f32;
            for second in group.as_chunks::<4>().0 {
                let level = mean(second);
                quietest = quietest.min(level);
                loudest = loudest.max(level);
            }
            if quietest < (reference * 0.16).max(160.) || quietest < 0.74 * loudest {
                continue;
            }
            let edge = (0..=start)
                .find(|&at| mean(&windows[at..at + 4]) >= 0.65 * loudest)
                .unwrap_or(start);
            return edge.saturating_sub(2) * WINDOW;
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

#[test]
fn a_long_quiet_final_phrase_survives_its_own_release() {
    let mut music = vec![5000.; 1100];
    for level in [
        2000., 1800., 1900., 1550., 1750., 1670., 1900., 1760., 1610., 1800., 1730., 1800., 1700.,
        1600., 1350., 1000., 700., 250.,
    ] {
        music.extend([level; 100]);
    }
    let cut = faded_edge(&music, false);
    assert!((125..=350).contains(&cut), "cut {cut} hops");
    // A continuous diminuendo with no second plateau still needs an
    // earlier entrance, even when it lasts several bars.
    let mut ramp = vec![5000.; 1100];
    ramp.extend((1..=1800).rev().map(|n| 5000. * n as f32 / 1800.));
    assert!(faded_edge(&ramp, false) >= 900);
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

    let allowed = DRIFT_SECONDS * RATE as f64;
    let limit = if drift * frames as f64 > allowed {
        (allowed / drift) as usize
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

// A clear pulse can disappear in the rest of the head, e.g. when a voice
// comes in. Recheck the quiet intro alone before committing to four bars.
// The earlier tempo is a length suggestion, never a synchronization claim.
fn quiet_overlap(
    old: &Edge<'_>,
    new: &Edge<'_>,
    a: &Rhythm,
    max: usize,
) -> Option<(usize, Option<u32>)> {
    let frames = (16. * a.beat * HOP as f64).round() as usize;
    if !a.steady() || frames < 6 * RATE || frames > max.min(10 * RATE) {
        return None;
    }
    let n = frames / HOP;
    let start = old.levels.len() - n;
    let tail = &old.levels[start..];
    let head = &new.levels[..n];
    if !levels::steady_gap(tail, head) {
        return None;
    }
    let local = edge_rhythm(head, &new.bass[..n], &new.treble[..n]);
    if let Some(b) = local {
        if !b.steady() || (b.beat / a.beat - 1.).abs() > MAX_DRIFT {
            return None;
        }
        let length = (16. * b.beat * HOP as f64).round() as usize;
        let length = if (6 * RATE..=max.min(10 * RATE)).contains(&length) {
            length
        } else {
            frames
        };
        return Some((length, Some(b.bpm())));
    }
    // A genuinely unmetered intro can follow a steady ending. If the
    // detected pulse belongs only to a previous verse, keep the short fade.
    let hits = &a.hits[a.hits.partition_point(|&hit| hit < start)..];
    (hits.len() >= 6 && hits.last()? - hits[0] >= n / 2).then_some((frames, None))
}

#[derive(Clone)]
pub(crate) struct Plan {
    pub(super) frames: usize,
    pub(super) recovery: usize,
    pub(super) trailing: usize,
    pub(super) leading: usize,
    pub(super) curve: Vec<[f32; 4]>,
    pub(super) sweep: Option<super::blend::Sweep>,
    pub(super) processing: super::strategy::Processing,
    pub(super) beat_frames: Option<usize>,
    // Position and period on the incoming grid, relative to the trimmed overlap.
    pub(super) center_beat: Option<(f32, f32)>,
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
                [outgoing.max(0.), incoming, 0., 0.]
            })
            .collect();
        Some(Self {
            frames,
            recovery: 0,
            curve,
            sweep: None,
            processing: Default::default(),
            beat_frames: None,
            center_beat: None,
            retimed: None,
            trailing: 0,
            leading: 0,
            info: json!({"simple":true,"style":"plain","curve":"auto","bass":false,"intro":0.,"matched":false}),
        })
    }

    #[cfg(test)]
    pub(super) fn new(tail: &[u8], head: &[u8], max: usize) -> Option<Self> {
        Self::analyze(tail, head, max, super::ending::Mode::Smart)
    }

    pub(super) fn analyze(
        tail: &[u8],
        head: &[u8],
        max: usize,
        mode: super::ending::Mode,
    ) -> Option<Self> {
        let use_grid = !matches!(
            mode,
            super::ending::Mode::Unmatched | super::ending::Mode::Fixed
        );
        let trim = if matches!(mode, super::ending::Mode::Fixed) {
            0
        } else {
            max
        };
        let old = Edge::new(tail, false, trim)?;
        let new = Edge::new(head, true, trim)?;
        // Keep a small reserve for device callbacks during preparation and
        // the next decoder read. Never fade away the only available audio.
        let available = (tail.len() / FRAME - old.quiet).min(head.len() / FRAME - new.quiet);
        let frames = max.min(available.saturating_sub(RATE / 10));
        let mut beats = if use_grid {
            (old.rhythm(), new.rhythm())
        } else {
            (None, None)
        };
        if frames < RATE / 3 {
            return None;
        }
        let join = beats.1.as_ref().and_then(|b| {
            if matches!(mode, super::ending::Mode::BeforeFade)
                && let Some(a) = beats.0.as_ref()
                && let Some(join) = phrase::before_fade(&old, a, b, frames)
            {
                return Some(join);
            }
            if beats.0.is_none()
                && let Some((grid, join)) = phrase::retry_tail(&old, &new, b, frames)
            {
                beats.0 = Some(grid);
                return Some(join);
            }
            phrase::choose(&old, &new, beats.0.as_ref(), b, frames)
        });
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
        let overlap = match (&beats.0, &beats.1) {
            (Some(a), None) => quiet_overlap(&old, &new, a, frames),
            _ => None,
        };
        let natural = if !use_grid {
            // An unmetered alternative tests a specific duration chosen
            // after measuring the first render, with the same edge guards.
            frames
        } else if let Some((length, _)) = overlap {
            length
        } else if join.is_none() && !matched {
            levels::duration(&old.levels, &new.levels, duration, frames.min(9 * RATE))
        } else {
            duration
        };
        let aligned_skip = join
            .as_ref()
            .map(|j| j.skip)
            .or_else(|| matched.then_some(0));
        let cue = if use_grid {
            lead::choose(&old, &new, beats.0.as_ref(), natural, frames, aligned_skip)
        } else {
            None
        };
        let drums = if cue.is_none()
            && let (Some(a), Some(b)) = (&beats.0, &beats.1)
        {
            let aligned = matched.then(|| {
                let end = old.levels.len() - join.as_ref().map_or(0, |j| j.cut);
                let length = join.as_ref().map_or(natural, |j| j.source);
                (
                    end.saturating_sub(length / HOP)..end,
                    aligned_skip.unwrap_or(0),
                )
            });
            phrase::drums::choose(&old, &new, a, b, frames, aligned)
        } else {
            None
        };
        let (natural, matched) = drums
            .as_ref()
            .map_or((natural, matched), |j| (j.frames, true));
        let join = drums.or(join);
        let (frames, matched) = if let Some(c) = &cue {
            // After a shorter release the old beat match may no longer
            // hold. Keep it only if the new window still has aligned hits.
            let mut selected = (c.frames, false);
            if matched
                && c.skip == 0
                && let (Some(a), Some(b)) = (&beats.0, &beats.1)
            {
                let aligned = align(a, b, &old, &new, c.frames, c.frames);
                if aligned.1
                    && aligned.0 + RATE / 10 >= c.frames
                    && aligned.0 >= (c.onset + 20) * HOP
                {
                    selected = aligned;
                }
            }
            selected
        } else {
            (natural, matched)
        };
        Self::compose(&old, &new, beats, (frames, matched), join, cue, overlap)
    }

    fn compose(
        old: &Edge<'_>,
        new: &Edge<'_>,
        beats: (Option<Rhythm>, Option<Rhythm>),
        (frames, matched): (usize, bool),
        join: Option<phrase::Join>,
        cue: Option<lead::Cue>,
        overlap: Option<(usize, Option<u32>)>,
    ) -> Option<Self> {
        let join = join.filter(|_| cue.is_none());
        if frames < RATE / 3 {
            return None;
        }
        // A louder entrance comes up more gradually. Interpolate these
        // gains per sample, with complementary bass through the midpoint.
        let source = join.as_ref().map_or(frames, |j| j.source);
        let (cut, skip) = match (&cue, &join) {
            (Some(c), _) => (c.cut, c.skip),
            (_, Some(j)) => (j.cut, j.skip),
            _ => (0, 0),
        };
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
            ..
        } = envelope;
        let mut pivot = 0.5 - bias * 0.7;
        let mut bass_width = 0.4;
        let ratio = rms(incoming) / rms(outgoing).max(1.);
        let blend = cue
            .as_ref()
            .map(|c| {
                let (before, voice) = incoming.split_at(c.onset);
                let first = rms(&voice[..voice.len().min(40)]);
                let old = rms(outgoing).max(1.);
                let backing = rms(&before[before.len() - 35..]) / first.min(old).max(1.);
                Blend::lead(
                    ratio,
                    (c.onset * HOP) as f32 / frames as f32,
                    c.residual,
                    backing,
                    first / old,
                )
            })
            .or_else(|| join.and_then(|j| j.blend))
            .or_else(|| overlap.map(|_| Blend::overlap(ratio)));
        if let Some(blend) = &blend {
            bass_width = blend.width;
            pivot = if matches!(blend.style, Style::Overlap | Style::Lead { .. }) {
                // Open the intro before passing the bass in the last half.
                // Finish before the exit filter removes the old low end.
                blend.center * (11. / 8.)
            } else {
                // Finish the swap just before the new kick.
                blend.center - bass_width * 0.5
            };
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
            } else if !matched {
                bass_width = (0.65 * RATE as f32 / frames as f32).min(0.4);
            }
        } else if beats.0.is_none() && beats.1.is_none() {
            bass_width = envelope.bass_width(pivot);
        }
        let count = frames.div_ceil(HOP);
        let curve: Vec<_> = (0..=count)
            .map(|i| {
                let t = i as f32 / count as f32;
                let (incoming, outgoing) = envelope.gains(t, blend.as_ref());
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
            "bpm_out":beats.0.as_ref().map(Rhythm::bpm),
            "bpm_in":beats.1.as_ref().map(Rhythm::bpm).or_else(|| cue.as_ref().and_then(|c| c.bpm)).or_else(|| overlap.and_then(|(_, bpm)| bpm)),
            "matched":matched, "curve":"auto", "bass":true, "bias":bias, "pivot":pivot,
            "bass_width":bass_width,
            "intro":leading as f64/RATE as f64, "outro":trailing as f64/RATE as f64
        });
        if let Some(cue) = cue {
            info["vocal_after"] = ((cue.onset * HOP) as f64 / RATE as f64).into();
            info["tail_seconds"] = ((frames - cue.onset * HOP) as f64 / RATE as f64).into();
        }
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
            recovery: 0,
            sweep,
            processing: Default::default(),
            center_beat: beats.1.as_ref().filter(|_| matched).and_then(|b| {
                let unit = HOP as f32 / frames as f32;
                b.hits
                    .iter()
                    .filter_map(|&hit| hit.checked_sub(skip))
                    .map(|hit| hit as f32 * unit)
                    .filter(|t| (0.42..=0.58).contains(t))
                    .min_by(|x, y| (x - 0.5).abs().total_cmp(&(y - 0.5).abs()))
                    .map(|t| (t, b.beat as f32 * unit))
            }),
            beat_frames: beats
                .0
                .as_ref()
                .filter(|b| b.steady())
                .map(|b| (b.beat * HOP as f64 * frames as f64 / source as f64).round() as usize),
            retimed,
            trailing,
            leading,
            curve,
            info,
        })
    }

    pub(super) fn record_envelope(&mut self) {
        self.info["envelope"] = super::blend::envelope(&self.curve, self.sweep.as_ref());
    }

    pub(super) fn source_frames(&self) -> usize {
        self.retimed.as_ref().map_or(self.frames, |(n, _)| *n)
    }

    pub(crate) fn target(&self) -> usize {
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

#[test]
fn rising_rhythmic_opening_survives_small_changes_in_level_and_alignment() {
    for (offset, start) in [(0, 1000), (1, 1200), (3, 1100)] {
        let mut head = Vec::new();
        for i in 0..1800 {
            let mut level: i16 = if i < 600 { start + i * 3 } else { 6000 };
            if (i + offset) % 50 < 3 {
                level *= 2;
            }
            head.extend(level.to_le_bytes().repeat(HOP * 2));
        }
        let opening = Edge::new(&head, true, RATE * 12).unwrap();
        assert_eq!(opening.quiet, 0, "offset {offset}");
        assert!(faded_edge(&opening.levels, true) >= 300);
    }
}

#[test]
fn quiet_intro_can_use_four_bars_without_skipping_or_claiming_sync() {
    let mut tail = Vec::new();
    for i in 0..1100 {
        let level = if i % 50 == 10 { 6000i16 } else { 3000 };
        tail.extend(level.to_le_bytes().repeat(HOP * 2));
    }
    let head = 1200i16.to_le_bytes().repeat(11 * RATE * 2);
    let plan = Plan::new(&tail, &head, 10 * RATE).unwrap();
    assert_eq!(plan.info["style"], "overlap");
    assert_eq!(plan.frames, 8 * RATE);
    assert_eq!((plan.leading, plan.trailing), (0, 0));
    assert!(plan.retimed.is_none());
    assert_eq!(plan.info["matched"], false);
    assert!(plan.info["bpm_in"].is_null());
    let rows = plan.info["envelope"].as_array().unwrap();
    assert!(rows[25][5].as_f64().unwrap() > 0.4);
    assert!(rows[75][4].as_f64().unwrap() > 0.4);
    assert!(rows[50][0].as_f64().unwrap() > 0.8 && rows[50][1].as_f64().unwrap() > 0.8);
    assert_eq!(rows[50][3], 0.);
    assert!(rows[85][3].as_f64().unwrap() > 0.9);
    assert!(Plan::new(&tail, &head, 7 * RATE).unwrap().sweep.is_none());
}

#[test]
fn an_earlier_verse_needs_local_confirmation_for_a_long_overlap() {
    let edge = |level| Edge {
        pcm: &[],
        levels: vec![level; 1600],
        bass: vec![100.; 1600],
        treble: vec![100.; 1600],
        quiet: 0,
    };
    let old = edge(3000.);
    let mut new = edge(1200.);
    let verse = Rhythm {
        beat: 50.,
        hits: (10..800).step_by(50).collect(),
        accents: vec![1.; 16],
    };
    let chosen = |head: &Edge<'_>| quiet_overlap(&old, head, &verse, 10 * RATE);
    assert!(chosen(&new).is_none());
    for i in (10..800).step_by(50) {
        new.levels[i] = 2400.;
    }
    assert_eq!(chosen(&new), Some((8 * RATE, Some(120))));
    new.levels.fill(1200.);
    for i in (10..800).step_by(40) {
        new.levels[i] = 2400.;
    }
    assert!(chosen(&new).is_none());
}
