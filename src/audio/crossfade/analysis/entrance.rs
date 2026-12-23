//! A quiet musical pickup is not silence. Propose a separate entry on
//! a repeated figure, then compare the two complete mixes before cutting.
use super::{Edge, HOP, RATE, rms};
use crate::audio::FRAME;

// Compare the contours across bars at different levels. A uniform
// tone, a single attack or a simple crescendo is not a repeating riff.
fn repeats(levels: &[f32], at: usize, period: usize) -> bool {
    let n = at.min(2 * period);
    if n < period || at + period + 2 > levels.len() {
        return false;
    }
    similar(&levels[at - n..], n, period, 0.12, 0.60)
}

pub(super) fn similar(
    part: &[f32],
    n: usize,
    period: usize,
    minimum: f32,
    correlation: f32,
) -> bool {
    debug_assert!(period >= 2 && n + period + 2 <= part.len());
    let mean = |s: &[f32]| s.iter().sum::<f32>() / n as f32;
    let x = mean(&part[..n]);
    (period - 2..=period + 2).any(|lag| {
        let y = mean(&part[lag..lag + n]);
        let (mut aa, mut ab, mut bb) = (0., 0., 0.);
        for i in 0..n {
            let a = part[i] - x;
            let b = part[i + lag] - y;
            aa += a * a;
            ab += a * b;
            bb += b * b;
        }
        aa > n as f32 * (minimum * x).powi(2)
            && bb > n as f32 * (minimum * y).powi(2)
            && ab > correlation * (aa * bb).sqrt()
    })
}

// Without a playlist mark, only consider a whole repeated opening.
// The initial pattern must return at a higher sustained level.
fn unmarked(edge: &Edge<'_>, grid: &super::Rhythm) -> Option<usize> {
    let levels = &edge.levels;
    for beats in [8., 16.] {
        let period = (beats * grid.beat).round() as usize;
        if !(250..=1000).contains(&period) || levels.len() < 2 * period + 60 {
            continue;
        }
        let Some(&hit) = grid.hits.iter().find(|&&i| i.abs_diff(period) <= 8) else {
            continue;
        };
        let first = &levels[..hit];
        let next = &levels[hit..2 * hit];
        let before = rms(first);
        let after = rms(next);
        if before < 40.
            || before > 0.53 * after
            || first.chunks(40).any(|s| rms(s) > after)
            || next
                .as_chunks::<100>()
                .0
                .iter()
                .any(|s| rms(s) < before * 1.2)
            || rms(&levels[hit..hit + 6]) <= 1.25 * rms(&levels[hit - 6..hit])
        {
            continue;
        }
        // Check the entire region to be skipped, including its pickup.
        if repeats(levels, hit, hit) && repeats(&edge.treble, hit, hit) {
            return Some(edge.quiet + (hit - 4) * HOP);
        }
    }
    None
}

pub(in crate::audio::crossfade) fn propose(head: &[u8], hint: f64) -> Option<usize> {
    if hint != 0. && !(2.5..=18.).contains(&hint) {
        return None;
    }
    // Apply just the silence gate here. All positions are relative
    // to the original decoder clock, including the leading silence.
    let edge = Edge::new(head, true, 0)?;
    let grid = edge.rhythm()?;
    let target = (hint * RATE as f64 - edge.quiet as f64) / HOP as f64;
    if !grid.steady() {
        return None;
    }
    if hint == 0. {
        return unmarked(&edge, &grid);
    }
    if target < 200. {
        return None;
    }
    let levels = &edge.levels;
    let candidate = grid
        .hits
        .iter()
        .copied()
        .filter(|&i| {
            if (i as f64 - target).abs() > (0.8 * grid.beat).min(45.) || i + 400 > levels.len() {
                return false;
            }
            let after = rms(&levels[i..i + 400]);
            let earlier = rms(&levels[..i]);
            earlier >= 40.
                && earlier < 0.62 * after
                && levels[..i].chunks(50).all(|s| rms(s) <= after)
                && rms(&levels[i..i + 6]) > 1.25 * rms(&levels[i - 6..i])
        })
        .min_by_key(|&i| ((i as f64 - target).abs() * 100.) as usize)?;
    if ![8., 16., 4.].into_iter().any(|beats| {
        let period = (beats * grid.beat).round() as usize;
        repeats(levels, candidate, period) && repeats(&edge.treble, candidate, period)
    }) {
        return None;
    }
    let skip = edge.quiet + (candidate - 4) * HOP;
    (skip * FRAME < head.len()).then_some(skip)
}

#[test]
fn an_unmarked_cut_requires_the_whole_quiet_pattern_to_return() {
    let grid = super::Rhythm {
        beat: 40.,
        hits: (0..25).map(|i| i * 40).collect(),
        accents: vec![1.; 25],
    };
    let pattern: Vec<_> = (0..1000)
        .map(|i| {
            let level = if i % 40 < 6 { 1600. } else { 350. };
            if i < 320 { level * 0.35 } else { level }
        })
        .collect();
    let mut edge = Edge {
        pcm: &[],
        levels: pattern.clone(),
        treble: pattern.clone(),
        bass: pattern,
        quiet: 2 * HOP,
    };
    assert_eq!(unmarked(&edge, &grid), Some(318 * HOP));
    edge.treble[..320].fill(40.);
    assert!(unmarked(&edge, &grid).is_none());
    edge.treble.clone_from(&edge.levels);
    edge.levels[..50].fill(2000.);
    assert!(unmarked(&edge, &grid).is_none());
}
