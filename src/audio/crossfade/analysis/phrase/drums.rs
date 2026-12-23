//! A tail can keep the pulse of the song long after its drums have
//! stopped. Match the last active bars to the actual opening attacks.
use super::{Blend, Edge, HOP, Join, RATE, Rhythm, Style, balance, rms};

#[derive(Clone, Copy)]
struct Hit {
    at: usize,
    bass: f32,
    bright: f32,
}

// The grid contains vocal and treble transients too. Confirm a fast
// low-frequency attack independently and compare it with other kicks
// on this side. Soft pulses in a decaying send should not set the phase.
fn kicks(edge: &Edge<'_>, grid: &Rhythm) -> Vec<Hit> {
    let mut hits = Vec::new();
    for &at in &grid.hits {
        let start = at.saturating_sub(3).max(4);
        let stop = (at + 4).min(edge.bass.len().saturating_sub(6));
        let rise = |i: usize| {
            let before = rms(&edge.bass[i - 4..i]);
            let after = rms(&edge.bass[i..i + 4]);
            after - before
        };
        let Some(i) = (start..stop).max_by(|&x, &y| rise(x).total_cmp(&rise(y))) else {
            continue;
        };
        let bass = rms(&edge.bass[i..i + 4]);
        if bass < 120. || rise(i) < bass * 0.26 || bass < 0.48 * rms(&edge.levels[i..i + 6]) {
            continue;
        }
        let bright = rms(&edge.treble[i - 4..i + 6]);
        hits.push(Hit {
            at: i,
            bass,
            bright,
        });
    }
    // A single loud fill does not define the level of a regular beat.
    let mut peaks: Vec<_> = hits.iter().map(|h| h.bass).collect();
    if peaks.len() >= 4 {
        let loud = *peaks.select_nth_unstable_by(3, |x, y| y.total_cmp(x)).1;
        hits.retain(|h| h.bass >= 0.44 * loud);
    }
    hits
}

// Compare the pattern of low and upper-band accents separately. Estimate
// phase from several attacks, so one late drum cannot shift a whole bar.
fn align(left: &[Hit], right: &[Hit], a: f64, b: f64, count: usize) -> Option<(f64, f32)> {
    let x = left[0].at as f64;
    let y = right[0].at as f64;
    let hit = |slice: &[Hit], at: f64| {
        let i = slice.partition_point(|h| (h.at as f64) < at - 2.5);
        slice.get(i).copied().filter(|h| h.at as f64 <= at + 2.5)
    };
    let mut shifts = Vec::new();
    let mut error = 0.;
    let mean = |hits: &[Hit]| {
        let n = hits.len().min(count);
        let avg = |f: fn(&Hit) -> f32| (hits[..n].iter().map(f).sum::<f32>() / n as f32).max(1.);
        (avg(|h| h.bass), avg(|h| h.bright))
    };
    let (al, ah) = mean(left);
    let (bl, bh) = mean(right);
    for i in 0..count {
        let (Some(l), Some(r)) = (hit(left, x + i as f64 * a), hit(right, y + i as f64 * b)) else {
            continue;
        };
        shifts.push(l.at as f64 - r.at as f64 * a / b);
        error += (l.bass / al - r.bass / bl).abs() + 0.48 * (l.bright / ah - r.bright / bh).abs();
    }
    if shifts.len() < (count - count / 4).max(4) {
        return None;
    }
    shifts.sort_unstable_by(f64::total_cmp);
    let offset = (shifts[shifts.len() / 2] + shifts[(shifts.len() - 1) / 2]) * 0.5;
    let jitter = shifts.iter().map(|s| (s - offset).abs()).sum::<f64>() / shifts.len() as f64;
    if jitter > 1.3 {
        return None;
    }
    Some((
        offset,
        error / shifts.len() as f32 + 0.12 * jitter as f32 + 0.15 * (count - shifts.len()) as f32,
    ))
}

pub(in crate::audio::crossfade::analysis) fn choose(
    old: &Edge<'_>,
    new: &Edge<'_>,
    a: &Rhythm,
    b: &Rhythm,
    max: usize,
    aligned: Option<(std::ops::Range<usize>, usize)>,
) -> Option<Join> {
    if max < 4 * RATE || !super::super::can_retime(a.beat, b.beat) {
        return None;
    }
    let left = kicks(old, a);
    let last = left.last()?.at;
    let n = old.levels.len();
    let coda = (n - last) as f64 >= 5. * a.beat;
    // Keep an existing match with active drums. Before a long coda
    // require a bar of real attacks and room for the incoming pickup.
    if left.len() < 7
        || aligned.is_some_and(|(window, skip)| {
            !coda || (skip == 0 && left.iter().filter(|h| window.contains(&h.at)).count() >= 4)
        })
    {
        return None;
    }
    let right = kicks(new, b);
    let first = right.first()?.at;
    let pickup = if coda { 1.25 } else { 2.25 };
    if right.len() < 6 || first as f64 > pickup * b.beat {
        return None;
    }
    let speed = a.beat / b.beat;
    let mut best = f32::INFINITY;
    let mut selected = None;
    // Prefer four bars of coincident attacks plus a bar of release.
    // If the drums run through the ending, align two bars and keep
    // the final bar under the new track without trimming the ending.
    let phrases: &[(usize, usize)] = if coda {
        &[(16, 4), (12, 4), (8, 8), (4, 4)]
    } else {
        &[(8, 4)]
    };
    for &(count, release) in phrases {
        let center = first as f64 + count as f64 * b.beat;
        let target = if coda { count } else { count + release } as f64;
        // The new track must be able to take the bass on this beat.
        if !right.iter().any(|h| (h.at as f64 - center).abs() <= 2.5) {
            continue;
        }
        for i in 0..left.len() {
            let span = (last - left[i].at) as f64 / a.beat + 1.;
            if span < target - 0.1 || span > target + 3.1 {
                continue;
            }
            let Some((start, error)) = align(&left[i..], &right, a.beat, b.beat, count) else {
                continue;
            };
            if start < 50. {
                continue;
            }
            let cross = start + center * speed;
            let end = if coda {
                ((cross + release as f64 * a.beat).round() as usize).min(n)
            } else {
                n
            };
            let source = end * HOP - (start * HOP as f64).round() as usize;
            let frames = (source as f64 / speed).round() as usize;
            let frames = if frames.abs_diff(source) < RATE / 200 {
                source
            } else {
                frames
            };
            if frames.max(source) > max
                || frames < 3 * RATE
                || frames + RATE / 10 > new.pcm.len()
                || n - end > 1200
                || center * HOP as f64 > 0.82 * frames as f64
            {
                continue;
            }
            let body = start as usize..last;
            let energy = rms(&old.levels[body.clone()]);
            let bass = rms(&old.bass[body]);
            // Do not mistake a breakdown before the final chorus for
            // the end. Leave enough music under the incoming release.
            if coda && rms(&old.bass[last + (1.5 * a.beat) as usize..]) > 0.53 * bass
                || old.levels[end..]
                    .chunks(75)
                    .any(|s| s.len() >= 25 && rms(s) > 0.68 * energy)
                || old.bass[end..]
                    .chunks(50)
                    .any(|s| s.len() >= 20 && rms(s) > 0.60 * bass)
            {
                continue;
            }
            let score = error + 0.1 * (span - target).abs() as f32;
            if score >= best {
                continue;
            }
            best = score;
            let center = (center * HOP as f64 / frames as f64) as f32;
            let width = (0.38 * b.beat * HOP as f64 / frames as f64) as f32;
            let level = rms(&new.levels[..frames / HOP]);
            selected = Some(Join {
                cut: n - end,
                skip: 0,
                frames,
                source,
                blend: Some(Blend {
                    style: Style::Drums { beats: count },
                    center,
                    width,
                    balance: [balance(energy, level); 2],
                }),
            });
        }
        if selected.is_some() {
            break;
        }
    }
    selected
}

#[test]
fn unaligned_active_ending_uses_both_grids_without_cutting_the_pickup_or_tail() {
    let pcm = vec![[0; super::super::FRAME]; 16 * RATE];
    let side = |period, pickup| {
        let hits: Vec<usize> = (pickup..1550).step_by(period).collect();
        let mut bass = vec![25.; 1600];
        for &i in &hits {
            bass[i..i + 5].fill(2000.);
        }
        let edge = Edge {
            pcm: &pcm,
            levels: bass.clone(),
            bass,
            treble: vec![100.; 1600],
            quiet: 0,
        };
        let grid = Rhythm {
            beat: period as f64,
            hits,
            accents: Vec::new(),
        };
        (edge, grid)
    };
    let (old, a) = side(50, 20);
    let (new, mut b) = side(52, 104);
    let select = |grid: &Rhythm| choose(&old, &new, &a, grid, 12 * RATE, None);
    let plan = select(&b).unwrap();
    assert_eq!((plan.cut, plan.skip), (0, 0));
    assert!(plan.frames > plan.source);
    assert!(choose(&old, &new, &a, &b, 12 * RATE, Some((800..1600, 0))).is_none());
    // The incoming beat where the bass would switch is missing.
    b.hits.remove(8);
    assert!(select(&b).is_none());
}
