//! Find the last sustained pulse before a recorded fade. Compare whole
//! beats so that a syncopated rest cannot look like the end of the song.
use super::{Edge, HOP, RATE, Rhythm, edge_rhythm, rms};
use crate::audio::FRAME;

pub(in crate::audio::crossfade) fn propose(tail: &[u8], trailing: usize) -> Option<usize> {
    let edge = Edge::new(tail, false, 0)?;
    let len = edge.levels.len();
    let n = len.checked_sub(trailing.saturating_sub(edge.quiet) / HOP)?;
    if n < 800 {
        return None;
    }
    let from = n.saturating_sub(2800);
    let grid = edge_rhythm(
        &edge.levels[from..n],
        &edge.bass[from..n],
        &edge.treble[from..n],
    )?;
    let at = boundary(&edge.levels[from..], n - from, &grid)?;
    let cut = edge.quiet + (len - from - at) * HOP;
    (cut + 6 * RATE <= tail.len() / FRAME).then_some(cut)
}

fn boundary(levels: &[f32], n: usize, grid: &Rhythm) -> Option<usize> {
    let two = (2. * grid.beat).round() as usize;
    let bar = 2 * two;
    for &at in &grid.hits {
        if at < 4 * bar || at + 100 > n || at + 800 < n || at + 3 * bar > levels.len() {
            continue;
        }
        let support = grid.hits.partition_point(|&h| h < at)
            - grid.hits.partition_point(|&h| h < at - 2 * bar);
        if support < 5 {
            continue;
        }
        let prior = rms(&levels[at - 2 * bar..at - bar]);
        let body = rms(&levels[at - bar..at]);
        if body < 180. || body < 0.82 * prior || body > 1.22 * prior {
            continue;
        }
        let remaining = &levels[at..];
        let first = rms(&remaining[..two]);
        let middle = rms(&remaining[bar..2 * bar]);
        let end = rms(&remaining[2 * bar..3 * bar]);
        // Require a gradual slope. A sudden step down to a quieter
        // arrangement is not a long fade.
        if !(0.48..=0.93).contains(&(first / body))
            || middle < 0.22 * body
            || middle > 0.82 * first
            || end > 0.8 * middle
            || rms(&remaining[remaining.len() - bar..]) > 0.35 * body
        {
            continue;
        }
        // A returning phrase can straddle two adjacent blocks. Slide the
        // meter by a quarter beat, including a window flush with EOF.
        let step = (two / 8).max(1);
        let mut lowest = body;
        let mut floor = body;
        let mut stable = 0;
        let returns = remaining
            .windows(two)
            .step_by(step)
            .chain(std::iter::once(&remaining[remaining.len() - two..]))
            .any(|chunk| {
                let v = rms(chunk);
                lowest = lowest.min(v);
                if v > 1.42 * lowest + 0.04 * body || v > 1.06 * body {
                    return true;
                }
                if v < 0.86 * floor || v < 0.12 * body {
                    stable = 0;
                    floor = v;
                } else {
                    stable += step;
                }
                stable >= 500
            });
        if !returns {
            return Some(at);
        }
    }
    None
}

#[test]
fn move_the_exit_to_an_active_beat_but_keep_a_return_or_quiet_phrase() {
    let grid = Rhythm {
        beat: 50.,
        hits: (0..1500).step_by(50).collect(),
        accents: vec![1.; 30],
    };
    let mut music = vec![2000.; 1200];
    music.extend((0..1000).map(|i| 2000. * (1. - i as f32 / 1000.)));
    let at = boundary(&music, 1500, &grid).unwrap();
    assert!((1200..=1350).contains(&at) && grid.hits.contains(&at));
    let mut reprise = music.clone();
    reprise[1900..2000].fill(1300.);
    assert!(boundary(&reprise, 1500, &grid).is_none());
    let mut quiet = music.clone();
    quiet[1530..2150].fill(600.);
    assert!(boundary(&quiet, 1500, &grid).is_none());
    music[1200..].fill(400.);
    assert!(boundary(&music, 1500, &grid).is_none());
}
