//! Look for a change of arrangement inside each song. A long release
//! can still have bass after the melody has finished, while the other
//! recording may repeat its opening figure before the verse arrives.
use super::super::lead::repeated;
use super::{Blend, Edge, HOP, Join, RATE, Rhythm, Style, accent_error, balance, rms};

struct Boundary {
    at: usize,
    before: f32,
    after: f32,
    change: f32,
    bright: f32,
    low: f32,
    repeated: bool,
}

fn boundaries(edge: &Edge<'_>, grid: &Rhythm, half: usize, head: bool) -> Vec<Boundary> {
    let n = edge.levels.len();
    let mut list = Vec::new();
    // A single missing hit may divide a repeated opening figure. Keep
    // the same two-beat bound as the outgoing grid and still require
    // measured matching accents elsewhere in the overlap.
    let gaps = grid.hits.windows(2).filter_map(|pair| {
        if !head
            || (half as f64) < 7. * grid.beat
            || ((pair[1] - pair[0]) as f64 - 2. * grid.beat).abs() > 2.
        {
            return None;
        }
        let at = (pair[0] + pair[1]).div_ceil(2);
        let trim = at.checked_sub(half)?;
        (trim <= half && trim <= 600 && repeated(&edge.levels[..trim])).then_some(at)
    });
    for at in grid.hits.iter().copied().chain(gaps) {
        if at < half || at + half > n {
            continue;
        }
        let trim = if head { at - half } else { n - at - half };
        // Don't skip a whole introduction or discard a returning chorus.
        if head && (trim > half || trim > 600) || !head && trim > 800 {
            continue;
        }
        let l = edge.section(at - half..at);
        let r = edge.section(at..at + half);
        if l.level.min(r.level) < 80. {
            continue;
        }
        let contrast = |band: &[f32]| {
            let span = half.min((grid.beat * 4.).round() as usize);
            let before = band[at - span..at].iter().sum::<f32>();
            let after = band[at..at + span].iter().sum::<f32>();
            after / before.max(1.)
        };
        let bright = contrast(&edge.treble);
        let low = contrast(&edge.bass);
        let change = r.sustained / l.sustained.max(1.);
        if head {
            // Moving the start past the first attack needs evidence that
            // the next phrase is building. Keep strong, unique openings.
            if trim > 12 && (change < 1.10 || rms(&edge.levels[..trim]) > r.level) {
                continue;
            }
        } else {
            if change > 0.85 || (change > 0.72 && bright > 0.68) {
                continue;
            }
            if trim > 0
                && edge.levels[at + half..]
                    .chunks(100)
                    .any(|s| s.len() >= 50 && rms(s) > 0.88 * l.level)
            {
                continue;
            }
        }
        list.push(Boundary {
            at,
            before: l.level,
            after: r.level,
            change,
            bright,
            low,
            repeated: head && repeated(&edge.levels[..trim]),
        });
    }
    list
}

pub(super) fn choose(
    old: &Edge<'_>,
    new: &Edge<'_>,
    a: &Rhythm,
    b: &Rhythm,
    max: usize,
) -> Option<Join> {
    let mut best = f32::INFINITY;
    let mut choice = None;
    // The strongest pulse can be an eighth note. Consider the longer
    // phrase as well, but never expand the decoder or overlap budget.
    for beats in [8, 16, 32] {
        let frames = (beats as f64 * b.beat * HOP as f64).round() as usize;
        let natural = (beats as f64 * a.beat * HOP as f64).round() as usize;
        let source = if natural.abs_diff(frames) > RATE / 30 {
            natural
        } else {
            frames
        };
        if frames.min(source) < 2 * RATE || frames.max(source) > max {
            continue;
        }
        let left = (source + HOP) / (2 * HOP);
        let right = (frames + HOP) / (2 * HOP);
        let exits = boundaries(old, a, left, false);
        if exits.is_empty() {
            continue;
        }
        let entries = boundaries(new, b, right, true);
        for x in exits {
            let end = x.at + left;
            let cut = old.levels.len() - end;
            if end * HOP < source + RATE / 5 {
                continue;
            }
            // A disappearing kick calls for a quick exchange. If the
            // high end falls away first, leave time for a gradual build.
            let build = x.bright < 0.7 && x.low > 0.8 && x.change > 0.5;
            if beats == 32 && !build {
                continue;
            }
            for y in &entries {
                let skip = y.at - right;
                if skip * HOP + frames + RATE / 10 > new.pcm.len() || cut + skip < 20 {
                    continue;
                }
                let Some(error) = accent_error(
                    a,
                    b,
                    x.at,
                    y.at,
                    end - source / HOP..end,
                    skip..skip + frames.div_ceil(HOP),
                ) else {
                    continue;
                };
                let goal = if build && y.change > 1.10 {
                    max as f32 / RATE as f32
                } else {
                    8. * b.beat as f32 / 100.
                };
                // A spectral opening over a continuing beat is stronger
                // evidence than a momentary dip in overall level.
                let brightness = x.bright / x.low.clamp(1., 1.5);
                let score = x.change - if build && y.repeated { 0.12 } else { 0. }
                    + 1.3 * brightness.min(1.)
                    + 1. / y.change.min(2.)
                    + 0.45 * error
                    + (cut + skip) as f32 * 0.0003
                    + 0.45 * (1. - balance(x.before, y.after))
                    + (frames as f32 / RATE as f32 - goal).abs() * 0.10;
                if score >= best {
                    continue;
                }
                best = score;
                let style = if build {
                    Style::Build
                } else if y.change > 1.8 {
                    Style::Lowpass
                } else {
                    Style::Highpass
                };
                let blend = Blend {
                    style,
                    center: 0.5,
                    width: 0.32 / beats as f32,
                    balance: [balance(x.before, y.before), balance(x.after, y.after)],
                };
                choice = Some(Join {
                    frames,
                    source,
                    cut,
                    skip,
                    blend: Some(blend),
                });
            }
        }
    }
    choice
}

#[test]
fn a_missing_anchor_needs_a_repeated_opening_and_two_measured_neighbors() {
    let mut edge = Edge {
        pcm: &[],
        levels: vec![800.; 1600],
        bass: vec![400.; 1600],
        treble: vec![100.; 1600],
        quiet: 0,
    };
    edge.levels[700..].fill(1800.);
    let mut grid = Rhythm {
        beat: 50.,
        hits: vec![650, 750],
        accents: vec![1., 1.],
    };
    let found = |edge: &Edge<'_>, grid: &Rhythm| {
        boundaries(edge, grid, 400, true)
            .iter()
            .any(|b| b.at == 700)
    };
    assert!(!found(&edge, &grid));
    for i in [3, 35, 91, 153, 185, 241] {
        edge.levels[i..i + 5].fill(1350.);
    }
    assert!(found(&edge, &grid));
    grid.hits[1] += 5;
    assert!(!found(&edge, &grid));
}
