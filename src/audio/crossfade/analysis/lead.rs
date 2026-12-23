//! A sustained centre entrance after a wide backing can expose a voice.
//! Make room for the first syllable. No title, saved cue or stem is needed.
use super::{Edge, HOP, MAX_DRIFT, RATE, Rhythm, edge_rhythm, rms};

#[cfg(test)]
mod tests;

// Keep the instrumental blend long enough to finish the main release.
const MIN_LEAD_IN: usize = 150;

struct Band {
    mid: f32,
    side: f32,
}

impl Band {
    fn prominent(&self, level: f32) -> bool {
        self.mid > 120_f32.max(1.9 * self.side).max(0.49 * level)
    }
}

// Compare mid and side in the same band. Average four stereo frames
// before measuring the 240–3600 Hz range at a quarter of the PCM rate.
fn bands(edge: &Edge<'_>, count: usize) -> Vec<Band> {
    let alpha = |hz: f32| 1. - (-std::f32::consts::TAU * hz * 4. / RATE as f32).exp();
    let (a, b) = (alpha(240.), alpha(3600.));
    let (mut low, mut high) = ([0.; 2], [0.; 2]);
    edge.pcm
        .as_chunks::<HOP>()
        .0
        .iter()
        .take(count)
        .map(|hop| {
            let mut power = [0.; 2];
            for group in hop.as_chunks::<4>().0 {
                let (mut left, mut right) = (0., 0.);
                for &[l, l2, r, r2] in group {
                    left += f32::from(i16::from_le_bytes([l, l2]));
                    right += f32::from(i16::from_le_bytes([r, r2]));
                }
                for (ch, sample) in [left + right, left - right].into_iter().enumerate() {
                    low[ch] += a * (sample - low[ch]);
                    high[ch] += b * (sample - high[ch]);
                    power[ch] += (high[ch] - low[ch]).powi(2);
                }
            }
            let [mid, side] = power.map(|v| (v / (HOP / 4) as f32).sqrt() / 8.);
            Band { mid, side }
        })
        .collect()
}

// A centred burst of noise can have the same energy as a lead. Look
// for periodic sections in both halves of a second, without insisting
// that every consonant has pitch. Reject a continuous steady tone.
fn voiced(edge: &Edge<'_>, at: usize) -> bool {
    let mut support = [0; 2];
    let mut changing = 0;
    for (i, block) in edge.pcm[at * HOP..(at + 100) * HOP]
        .as_chunks::<{ 4 * HOP }>()
        .0
        .iter()
        .enumerate()
    {
        let mut mid = [0.; HOP];
        let mut low = 0.;
        for (sample, group) in mid.iter_mut().zip(block.as_chunks::<4>().0) {
            let mut value = 0.;
            for &[l, l2, r, r2] in group {
                value +=
                    f32::from(i16::from_le_bytes([l, l2])) + f32::from(i16::from_le_bytes([r, r2]));
            }
            low += 0.13 * (value - low);
            *sample = value - low;
        }
        // 80–480 Hz at 11,025 samples/s. Compare normalized energy so a
        // single loud hit cannot dominate all the blocks in the phrase.
        let mut best = 0f32;
        for lag in 23..=137 {
            let (mut dot, mut power) = (0., 1.);
            for (&a, &b) in mid.iter().zip(&mid[lag..]) {
                dot += a * b;
                power += a * a + b * b;
            }
            best = best.max(2. * dot / power);
        }
        support[usize::from(i >= 12)] += usize::from(best > 0.55);
        changing += usize::from(best < 0.9);
    }
    support[0] >= 3 && support[1] >= 3 && changing >= 4
}

pub(super) fn entrance(edge: &Edge<'_>, limit: usize) -> Option<usize> {
    // Demand support throughout the following second, allowing short
    // gaps between words. A bass hit or isolated snare is insufficient.
    let band = bands(edge, limit + 100);
    let active = |i: usize| band[i].prominent(edge.levels[i]);
    let strength =
        |i: usize, n: usize| band[i..i + n].iter().map(|b| b.mid).sum::<f32>() / n as f32;
    for i in 100..=band.len().saturating_sub(100) {
        if !active(i) || active(i - 1) || (i..i + 10).filter(|&j| active(j)).count() < 7 {
            continue;
        }
        if (i - 80..i).filter(|&j| active(j)).count() > 10
            || (i..i + 100).filter(|&j| active(j)).count() < 55
            || (i + 50..i + 100).filter(|&j| active(j)).count() < 15
        {
            continue;
        }
        let preceding = &band[i - 60..i];
        if rms(&edge.levels[i - 25..i]) < 100.
            || preceding.iter().map(|b| b.side).sum::<f32>()
                < 0.6 * preceding.iter().map(|b| b.mid).sum::<f32>()
            || strength(i, 50) < 1.8 * strength(i - 50, 50).max(100.)
            || strength(i, 10) < 1.6 * strength(i - 20, 20).max(100.)
        {
            continue;
        }
        // Do not jump past an earlier centred phrase to reach a later one.
        if band[..i].chunks(50).enumerate().any(|(chunk, part)| {
            part.len() >= 30
                && (chunk * 50..chunk * 50 + part.len())
                    .filter(|&j| active(j))
                    .count()
                    > 24
        }) {
            return None;
        }
        // If this entrance cannot be identified, do not cut through it
        // in search of a later one.
        return voiced(edge, i).then_some(i);
    }
    None
}

// Verify repeated dynamics across adjacent halves of a musical phrase.
// Normalizing the two halves avoids treating a constant bed as a repeat.
pub(super) fn repeated(levels: &[f32]) -> bool {
    let n = levels.len() / 2;
    if n < 100 {
        return false;
    }
    let mean = |s: &[f32]| s.iter().sum::<f32>() / s.len() as f32;
    let left = mean(&levels[..n]);
    let right = mean(&levels[n..]);
    if left.min(right) < 100. || left.min(right) < 0.8 * left.max(right) {
        return false;
    }
    // Both endpoints can land between analysis hops after decoding.
    (n - 2..=n + 2).any(|lag| {
        let (mut aa, mut bb, mut ab) = (0., 0., 0.);
        for (&x, &y) in levels.iter().zip(&levels[lag..]) {
            let (a, b) = (x - left, y - right);
            aa += a * a;
            bb += b * b;
            ab += a * b;
        }
        aa.min(bb) > n as f32 * (left.min(right) * 0.025).powi(2) && ab > 0.4 * (aa * bb).sqrt()
    })
}

pub(super) struct Cue {
    pub frames: usize,
    pub cut: usize,
    pub skip: usize,
    pub bpm: Option<u32>,
    pub onset: usize,
    pub residual: f32,
}

pub(super) fn choose(
    old: &Edge<'_>,
    new: &Edge<'_>,
    beat: Option<&Rhythm>,
    natural: usize,
    max: usize,
    aligned_skip: Option<usize>,
) -> Option<Cue> {
    if natural < RATE * 3 / 2 {
        return None;
    }
    let limit = aligned_skip.map_or((max / HOP + 600).min(1700), |skip| skip + natural / HOP);
    let at = entrance(new, limit)?;
    if at < MIN_LEAD_IN {
        return None;
    }
    // Let a quiet, filtered remnant sit under the first syllable. Bound
    // it by the incoming phrase so it never competes with a soft voice.
    let tail = &old.levels[old.levels.len() - 100..];
    let ratio = (rms(&new.levels[at..at + 80]) / rms(tail).max(1.)).min(1.);
    let residual = (0.34 * ratio).clamp(0.055, 0.21);
    let pulse = beat.filter(|b| b.steady()).map_or(50., |b| b.beat as f32);
    let carry = (pulse * (0.95 + 0.65 * ratio)).round().clamp(35., 95.) as usize;
    // A lead inside a normal fade needs no musical cuts. Move the
    // beginning of the fade so the outgoing song still reaches EOF.
    let skip = aligned_skip.unwrap_or(0).min(at - MIN_LEAD_IN);
    if (at - skip) * HOP <= natural {
        let duration = ((at - skip + carry) * HOP).min(max);
        if duration < (at - skip + 20) * HOP {
            return None;
        }
        return Some(Cue {
            frames: duration,
            cut: 0,
            skip,
            bpm: None,
            onset: at - skip,
            residual,
        });
    }
    // For a later entrance, only replace a repeated instrumental phrase.
    // Require compatible local pulses, repeats on BOTH sides, and no
    // strong new section in the material that would be discarded.
    let a = beat?;
    let n = (16. * a.beat).round() as usize;
    if !a.steady() || !(600..=1000).contains(&n) || n * HOP > max || at <= n {
        return None;
    }
    // A transient on the window boundary may lose its final flank to
    // codec padding. Include up to half a beat of context on a retry.
    // Neither the extra samples nor the vocal become part of the skip.
    let pulse = |end: usize| edge_rhythm(&new.levels[..end], &new.bass[..end], &new.treble[..end]);
    let b = pulse(n).or_else(|| pulse((n + (a.beat * 0.5).round() as usize).min(at)))?;
    if !b.steady() || (b.beat / a.beat - 1.).abs() > MAX_DRIFT {
        return None;
    }
    let phrase = (16. * b.beat).round() as usize;
    if phrase * HOP > max || phrase > 1000 {
        return None;
    }
    let head = &new.levels[..phrase];
    let tail = &old.levels[old.levels.len() - phrase..];
    let threshold = 0.3 * rms(head);
    let start = head.iter().position(|&x| x > threshold)?;
    let skip = start + phrase;
    let before = at.checked_sub(skip)?;
    // On a verified repeating instrumental, spend up to one more beat
    // on the filtered tail, keeping the level at the syllable unchanged.
    let length = before
        + carry
        + (b.beat.round() as usize)
            .min(60)
            .min(phrase.saturating_sub(before + carry));
    if !(phrase / 4..=phrase * 3 / 4).contains(&before)
        || length > phrase
        || phrase - length > 600
        || start > 20
        || !repeated(tail)
        || !repeated(&new.levels[start..skip])
    {
        return None;
    }
    let stable = |s: &[f32]| {
        let level = rms(s);
        s.windows(75)
            .step_by(25)
            .all(|part| (0.7..=1.35).contains(&(rms(part) / level)))
    };
    if !stable(tail)
        || !stable(head)
        || rms(head) > rms(tail) * 0.75
        || rms(head) > rms(&new.levels[at..at + 100]) * 0.85
    {
        return None;
    }
    Some(Cue {
        frames: length * HOP,
        cut: phrase - length,
        skip,
        bpm: Some(b.bpm()),
        onset: at - skip,
        residual,
    })
}
