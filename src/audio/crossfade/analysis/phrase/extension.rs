//! Keep the pickup of a fast, short aligned transition. Try moving it
//! back by whole bars only while both recordings support that phase.
use super::{Edge, HOP, Join, RATE, Rhythm, Style, rms};

// The start of a live snapshot depends on device consumption. If the
// full tail has no grid, try a fixed segment ending at the last music.
// Only promote a grid that sustains the entire extended transition.
pub(in super::super) fn retry_tail(
    old: &Edge<'_>,
    new: &Edge<'_>,
    b: &Rhythm,
    max: usize,
) -> Option<(Rhythm, Join)> {
    if b.beat * 8. > 300. || !b.steady() || max < 3 * RATE {
        return None;
    }
    let len = old.levels.len();
    let offset = len.checked_sub(if len >= 2400 { 2400 } else { 1200 })?;
    let mut grid = super::super::edge_rhythm(
        &old.levels[offset..],
        &old.bass[offset..],
        &old.treble[offset..],
    )?;
    for hit in &mut grid.hits {
        *hit += offset;
    }
    let join = super::choose(old, new, Some(&grid), b, max)?;
    matches!(join.blend.as_ref()?.style, Style::Phrase).then_some((grid, join))
}

// The proposed exit already falls on a measured beat. Go back by
// whole bars and align the incoming pickup without discarding it.
// Check the local accents even if a break made the full grid sparse.
pub(in super::super) fn before_fade(
    old: &Edge<'_>,
    a: &Rhythm,
    b: &Rhythm,
    max: usize,
) -> Option<Join> {
    let rate = a.beat / b.beat;
    let first = *b.hits.first()? as f64;
    if (rate - 1.).abs() > 0.05 || (rate - 1.).abs() <= super::super::MAX_DRIFT || first > b.beat {
        return None;
    }
    let n = old.levels.len() as f64;
    for beats in [16., 12., 8.] {
        let expected = beats * b.beat + first;
        let Some(span) = [0., 1., -1., 2., -2.]
            .into_iter()
            .map(|d| expected + d)
            .find(|&len| supported(a, b, n - len * rate, rate, len))
        else {
            continue;
        };
        let start = n - span * rate;
        let frames = (span * HOP as f64).round() as usize;
        let source = (span * rate * HOP as f64).round() as usize;
        if start < 50. || frames.max(source) > max || frames < 3 * RATE {
            continue;
        }
        let Some(center) = b
            .hits
            .iter()
            .map(|&h| h as f64 / span)
            .filter(|t| (0.35..=0.65).contains(t))
            .min_by(|x, y| (x - 0.5).abs().total_cmp(&(y - 0.5).abs()))
        else {
            continue;
        };
        return Some(Join {
            frames,
            source,
            cut: 0,
            skip: 0,
            blend: Some(super::Blend {
                style: Style::Phrase,
                center: center as f32,
                width: (0.4 * b.beat / span) as f32,
                balance: [1.; 2],
            }),
        });
    }
    None
}

fn supported(a: &Rhythm, b: &Rhythm, from: f64, rate: f64, end: f64) -> bool {
    let mut hits = [0; 3];
    for &at in &a.hits {
        let t = (at as f64 - from) / rate;
        if !(0. ..end).contains(&t) {
            continue;
        }
        let k = b.hits.partition_point(|&h| (h as f64) < t - 2.);
        if b.hits
            .get(k)
            .is_some_and(|&h| (h as f64 - t).abs() <= 2. && (h as f64) < end)
        {
            hits[((3. * t / end) as usize).min(2)] += 1;
        }
    }
    hits.iter().all(|&n| n >= 2) && hits.iter().sum::<usize>() as f64 >= 0.58 * end / b.beat
}

pub(super) fn lengthen(
    join: &mut Join,
    old: &Edge<'_>,
    new: &Edge<'_>,
    a: &Rhythm,
    b: &Rhythm,
    max: usize,
) {
    let Some(blend) = &mut join.blend else { return };
    if join.frames >= 3 * RATE
        || join.skip != 0
        || !matches!(blend.style, Style::Lowpass | Style::Build | Style::Highpass)
        || (a.beat / b.beat - 1.).abs() > 0.04
    {
        return;
    }
    let n = old.levels.len() - join.cut;
    // A musical release that has already dropped by over 6 dB should
    // retain the short exchange at the last kick.
    let tail = &old.levels[n - join.source / HOP..n];
    let split = tail.len() / 2;
    if rms(&tail[split..]) < 0.5 * rms(&tail[..split]) {
        return;
    }
    for beats in [16., 8., 4.] {
        let frames = join.frames + (beats * b.beat * HOP as f64).round() as usize;
        let source = join.source + (beats * a.beat * HOP as f64).round() as usize;
        if frames.max(source) > max.min(8 * RATE)
            || source + RATE / 2 > n * HOP
            || frames + RATE / 10 > new.pcm.len()
        {
            continue;
        }
        let span = frames as f64 / HOP as f64;
        let rate = source as f64 / frames as f64;
        if !supported(a, b, n as f64 - source as f64 / HOP as f64, rate, span) {
            continue;
        }
        // Retain the phase of the original switch, advancing it by
        // half the added bars. Keep the low-end exchange beat-sized.
        blend.center = (blend.center * join.frames as f32 + 0.5 * (frames - join.frames) as f32)
            / frames as f32;
        blend.width *= join.frames as f32 / frames as f32;
        blend.style = Style::Phrase;
        join.frames = frames;
        join.source = source;
        return;
    }
}

#[test]
fn ending_on_a_beat_still_needs_two_matching_patterns() {
    let grid = |beat: usize, pickup: usize| Rhythm {
        beat: beat as f64,
        hits: (pickup..1600).step_by(beat).collect(),
        accents: vec![],
    };
    let old = Edge {
        pcm: &[],
        levels: vec![1500.; 1600],
        bass: vec![],
        treble: vec![],
        quiet: 0,
    };
    let a = grid(50, 0);
    let mut b = grid(52, 5);
    let j = before_fade(&old, &a, &b, 10 * RATE).unwrap();
    assert_eq!((j.skip, j.cut), (0, 0));
    assert_eq!(j.frames, 837 * HOP);
    assert!(j.source < j.frames);
    b.hits.retain(|&h| h < 250);
    assert!(before_fade(&old, &a, &b, 10 * RATE).is_none());
    assert!(before_fade(&old, &a, &grid(60, 0), 10 * RATE).is_none());
}

#[test]
fn retry_keeps_the_same_phase_when_the_snapshot_start_moves() {
    let pcm = vec![[0; super::super::FRAME]; 29 * RATE];
    let edge = |levels: Vec<f32>| Edge {
        pcm: &pcm[..levels.len() * HOP],
        bass: levels.clone(),
        treble: levels.clone(),
        levels,
        quiet: 0,
    };
    let pulse = |i: usize| if i % 32 == 10 { 3000. } else { 700. };
    let new = edge(
        (0..1200)
            .map(|i| pulse(i) * if i < 138 { 0.3 } else { 1. })
            .collect(),
    );
    let b = new.rhythm().unwrap();
    for len in [2600, 2777, 2900] {
        let old = edge(
            (0..len)
                .map(|i| {
                    let t = 3200 + i - len;
                    pulse(t) * if t < 3200 - 118 { 1. } else { 0.75 }
                })
                .collect(),
        );
        let (grid, join) = retry_tail(&old, &new, &b, 8 * RATE).unwrap();
        assert_eq!(grid.hits.last(), Some(&(len - 22)));
        assert_eq!(join.frames, 768 * HOP);
        assert!(retry_tail(&old, &new, &b, 3 * RATE).is_none());
    }
}

#[test]
fn extended_alignment_requires_accents_throughout_the_overlap() {
    let grid = |period: usize, n: usize| Rhythm {
        beat: period as f64,
        hits: (0..n).map(|i| 10 + i * period).collect(),
        accents: vec![1.; n],
    };
    let a = grid(32, 24);
    let b = grid(31, 24);
    assert!(supported(&a, &b, 0., 32. / 31., 744.));
    assert!(!supported(&a, &b, 12., 32. / 31., 744.));
    assert!(!supported(&a, &grid(31, 16), 0., 32. / 31., 744.));
    let pcm = vec![[0; super::super::FRAME]; 10 * RATE];
    let edge = Edge {
        pcm: &pcm,
        levels: vec![1200.; 768],
        bass: vec![700.; 768],
        treble: vec![80.; 768],
        quiet: 0,
    };
    let short = || Join {
        frames: 248 * HOP,
        source: 256 * HOP,
        cut: 0,
        skip: 0,
        blend: Some(super::Blend {
            style: Style::Lowpass,
            center: 0.5,
            width: 0.04,
            balance: [1.; 2],
        }),
    };
    let mut plan = short();
    lengthen(&mut plan, &edge, &edge, &a, &b, 8 * RATE);
    assert_eq!(plan.frames, 496 * HOP);
    assert_eq!(plan.source, 512 * HOP);
    assert_eq!((plan.skip, plan.cut), (0, 0));
    let mut limited = short();
    lengthen(&mut limited, &edge, &edge, &a, &b, 3 * RATE);
    assert_eq!(limited.frames, 248 * HOP);
}
