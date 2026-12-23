//! Find section changes that a single grid over the entire opening misses.
//! All positions here refer to 10 ms blocks after digital silence.
use super::{
    Blend, Edge, HOP, RATE, Rhythm, Style, accent_error, entrance, lead, phrase::Join, rms,
};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Section {
    Restart, // a break separates irregular backing from a sustained pulse
    Bridge,  // a drum-only opening gives way to a sustained upper part
    Hook,    // the same figure repeats on both sides of the selected bar
}

// A break has to last through several beats. A momentary loss of bass
// between two kicks is not a transition point.
fn restart(e: &Edge<'_>) -> Option<usize> {
    let n = e.levels.len();
    let mut best = None;
    let mut score = 0.;
    for i in (750..n.saturating_sub(245)).step_by(3) {
        let after = rms(&e.bass[i..i + 200]);
        let before = rms(&e.bass[i - 145..i]);
        if after < 500.
            || before > 0.42 * after
            || rms(&e.bass[i - 360..i - 200]) < 0.54 * after
            || rms(&e.levels[i..i + 200]) < 1.38 * rms(&e.levels[i - 145..i])
            || rms(&e.levels[i - 145..i]) < 300.
        {
            continue;
        }
        let rise = rms(&e.bass[i..i + 15]) - rms(&e.bass[i - 15..i]);
        if rise > 0.55 * after
            && rise > score
            && e.bass[i..i + 225]
                .as_chunks::<75>()
                .0
                .iter()
                .all(|p| rms(p) > 0.6 * after)
        {
            score = rise;
            best = Some(i)
        }
    }
    let at = best?;
    // Verify independent attacks after the break, even if speech or a
    // different metre prevented the full opening from producing a grid.
    let start = at.saturating_sub(150);
    let g = super::edge_rhythm(&e.levels[start..], &e.bass[start..], &e.treble[start..])?;
    (g.hits.iter().filter(|&&h| h + start + 4 >= at).count() >= 5).then_some(at)
}

fn landmarks(e: &Edge<'_>, grid: Option<&Rhythm>, matched: bool) -> Vec<(usize, Section)> {
    let Some(b) = grid else {
        return restart(e)
            .map(|p| vec![(p, Section::Restart)])
            .unwrap_or_default();
    };
    let n = e.levels.len();
    let bar = (4. * b.beat).round() as usize;
    let mut points = vec![];
    if n < bar * 2 {
        return points;
    }
    if b.steady() {
        // Preserve the first statement of a unique vocal. Require a second
        // copy of the complete two-bar figure in at least two bands.
        if matched || b.hits[0] > bar / 2 || n < bar * 4 + 10 {
            return points;
        }
        let span = 2 * bar;
        let copy = [&e.levels, &e.bass, &e.treble]
            .into_iter()
            .filter(|s| entrance::similar(s, span, span, 0.12, 0.71))
            .count();
        if copy < 2 || rms(&e.levels[..span]) < 500. {
            return points;
        }
        for bars in [2, 4] {
            if bars == 4
                && (n < 5 * bar + 2 || !entrance::similar(&e.treble, 3 * bar, span, 0.12, 0.65))
            {
                continue;
            }

            let at = b.hits[0] + bars * bar;
            if let Some(&j) = b.hits.iter().find(|&&j| j.abs_diff(at) <= 4) {
                points.push((j, Section::Hook))
            }
        }
    } else {
        // Find a reprise after a sustained change in instrumentation.
        // Keep only measured attacks. Do not extrapolate into the break.
        let first = rms(&e.bass[..bar * 2]);
        for &at in &b.hits {
            if at < 4 * bar || at + bar >= n || first < 400. {
                continue;
            }
            let gap = rms(&e.bass[at - 2 * bar..at]);
            if gap < first * 0.25
                && rms(&e.bass[at..at + bar]) > 1.5 * gap
                && rms(&e.treble[at - bar..at]) > 0.8 * rms(&e.treble[..bar * 2])
                && b.hits
                    .iter()
                    .filter(|&&h| h >= at && h <= at + 2 * bar)
                    .count()
                    >= 3
            {
                points.push((at, Section::Bridge));
                break;
            }
        }
    }
    points
}

// Compare the pattern of onsets across bass, full-band and high-frequency
// contours, including offbeats. Ignore the pitch of the two recordings.
fn pattern(a: &Edge<'_>, b: &Edge<'_>, x: usize, y: usize, steps: usize, beat: [f64; 2]) -> f32 {
    fn strike(band: &[f32], i: usize) -> f32 {
        if i < 4 || i + 5 >= band.len() {
            return 0.;
        }
        let before = rms(&band[i - 4..i]);
        let after = rms(&band[i..i + 5]);
        ((after - before) / (after + 80.)).clamp(0., 1.)
    }
    let mut ab = 0.;
    let mut aa = 0.;
    let mut bb = 0.;
    for (l, r) in [
        (&a.bass, &b.bass),
        (&a.levels, &b.levels),
        (&a.treble, &b.treble),
    ] {
        for j in 1..steps * 2 {
            let off = (j as f64 - steps as f64) * 0.5;
            let peak = |s: &[f32], i: usize, p: f64| {
                let k = (i as f64 + off * p).round() as usize;
                (k.saturating_sub(2)..=k + 2)
                    .map(|h| strike(s, h))
                    .fold(0., f32::max)
            };
            let u = peak(l, x, beat[0]);
            let v = peak(r, y, beat[1]);
            aa += u * u;
            bb += v * v;
            ab += u * v;
        }
    }
    ab / (aa * bb).sqrt().max(0.01)
}

struct Choice {
    join: Join,
    score: f32,
    kind: Section,
}

pub(super) fn select(
    old: &Edge<'_>,
    new: &Edge<'_>,
    a: &Rhythm,
    b: Option<&Rhythm>,
    max: usize,
    incoming: usize,
    matched: bool,
) -> Vec<(Join, &'static str)> {
    let n = old.levels.len();
    let points = landmarks(new, b, matched);
    if points.is_empty() || lead::entrance(new, new.levels.len()).is_some() {
        return vec![];
    }
    let beat = b.map_or(a.beat, |g| g.beat);
    // Allow small measurement rounding at the 8% boundary only when the
    // residual timing error at both ends is below half a 10 ms block.
    let actual = a.beat.clamp(beat / 1.08, beat * 1.08);
    let mut choices = vec![];
    for steps in [8, 16, 32] {
        let span = steps as f64;
        let frames = (span * beat * HOP as f64).round() as usize;
        let source = (span * actual * HOP as f64).round() as usize;
        if frames.max(source) > max
            || frames.min(source) < 5 * RATE / 2
            || (a.beat - actual).abs() * span > 1.
        {
            continue;
        }
        let half = (frames + HOP) / (2 * HOP);
        let side = (source + HOP) / (2 * HOP);
        let mut best: Vec<Choice> = vec![];
        for &(y, kind) in &points {
            let Some(skip) = y.checked_sub(half) else {
                continue;
            };
            if !(150..=1700).contains(&skip)
                || new.quiet + skip * HOP + 3 * frames > incoming
                || skip * HOP + frames + RATE / 2 > new.pcm.len()
                || kind == Section::Restart && half > 300
                || kind == Section::Hook && skip > 3 * (4. * beat).round() as usize + beat as usize
            {
                continue;
            }
            for &x in &a.hits {
                if x < side + 200 || x + side > n {
                    continue;
                }
                let cut = n - x - side;
                if cut > 800
                    || (kind == Section::Hook && cut > beat as usize * 2)
                    || (kind == Section::Restart && cut > beat.round() as usize)
                {
                    continue;
                }
                let drop = rms(&old.levels[x..x + side]) / rms(&old.levels[x - side..x]).max(1.);
                if drop > 1.55 || (kind == Section::Bridge && drop > 0.74) {
                    continue;
                }
                if kind != Section::Restart
                    && cut > 40
                    && old.levels[x + side..]
                        .chunks(50)
                        .any(|p| p.len() >= 25 && rms(p) > 1.05 * rms(&old.levels[x - side..x]))
                {
                    continue;
                }
                let fit = pattern(old, new, x, y, steps, [actual, beat]);
                let err = if let Some(b) = b {
                    let Some(err) = accent_error(a, b, x, y, x - side..x + side, skip..y + half)
                    else {
                        continue;
                    };
                    err
                } else {
                    0.
                };
                let score = 0.6 * drop + err - 1.6 * fit + 0.001 * cut as f32;
                best.push(Choice {
                    score,
                    kind,
                    join: Join {
                        cut,
                        skip,
                        source,
                        frames,
                        blend: Some(Blend {
                            style: Style::Lowpass,
                            center: 0.5,
                            width: 0.32 / steps as f32,
                            balance: [1.; 2],
                        }),
                    },
                });
            }
        }
        best.sort_by(|x, y| x.score.total_cmp(&y.score));
        choices.extend(best.into_iter().take(2));
    }
    choices.sort_by(|x, y| x.score.total_cmp(&y.score));
    choices.truncate(3);
    choices
        .into_iter()
        .map(|p| {
            (
                p.join,
                match p.kind {
                    Section::Restart => "restart",
                    Section::Bridge => "bridge",
                    Section::Hook => "hook",
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;
