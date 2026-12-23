//! Cheap estimates for ordering a playlist. Measure the two candidate
//! exchange lengths once per edge. Only playback chooses exact samples.
use super::{MAX_DRIFT, can_retime, phrase, pulse, tempo_distance};
pub(crate) use pulse::Attacks;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Shape {
    pub(crate) steady: bool,
    // At 8 and 16 beats, respectively. Missing windows are never padded.
    changes: [Option<Change>; 2],
}

// Sustained and upper-band ratios (percent of the body) and attenuation
// of the body relative to the recording's peak (dB).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Change(u8, u8, u8);

#[cfg(test)]
pub(crate) fn measure(
    levels: &[f32],
    bass: &[f32],
    treble: &[f32],
    tail: bool,
    reference: f32,
) -> (Option<u32>, Shape) {
    let (bpm, shape, _) = inspect([levels, bass, treble], tail, reference);
    (bpm, shape)
}

pub(crate) fn inspect(
    [levels, bass, treble]: [&[f32]; 3],
    tail: bool,
    reference: f32,
) -> (Option<u32>, Shape, Attacks) {
    let (grid, attacks) = pulse::inspect(levels, bass, treble);
    let steady = grid.as_ref().is_some_and(|g| g.steady());
    let n = levels.len();
    let changes = [4., 8.].map(|count| {
        let beat = grid.as_ref().map_or(50., |g| g.beat);
        let half = (count * beat).round() as usize;
        if 2 * half > n {
            return None;
        }
        let center = if tail { n - half } else { half };
        let at = if let Some(g) = grid.as_ref().filter(|_| steady) {
            // Mirroring playback, require support near the bass exchange.
            g.hits
                .iter()
                .copied()
                .min_by_key(|i| i.abs_diff(center))
                .filter(|i| i.abs_diff(center) as f64 <= beat)?
        } else {
            center
        };
        let span = (3. * beat).round() as usize;
        if at < span || at + span > n {
            return None;
        }
        let before = phrase::section(&levels[at - span..at], &bass[at - span..at]);
        let after = phrase::section(&levels[at..at + span], &bass[at..at + span]);
        let (body, edge) = if tail {
            (before, after)
        } else {
            (after, before)
        };
        if body.level < 80. {
            return None;
        }
        let percent = |a: f32, b: f32| (100. * a / b.max(1.)).round() as u8;
        Some(Change(
            percent(edge.sustained, body.sustained),
            percent(edge.upper, body.upper),
            (20. * (reference / body.level).log10())
                .round()
                .clamp(0., 40.) as u8,
        ))
    });
    (grid.map(|g| g.bpm()), Shape { steady, changes }, attacks)
}

pub(crate) fn drift(a: u32, b: u32) -> f32 {
    tempo_distance(f64::from(a), f64::from(b)) as f32
}

impl Shape {
    // The full four-bar handoff requires two local grids that playback
    // can actually align. A track-wide BPM or octave match cannot prove it.
    pub(crate) fn direct_fit(self, next: Self, local: Option<(u32, u32)>) -> (f32, f32) {
        let Some((a, b)) = local else {
            return (0., 0.);
        };
        if !self.steady || !next.steady || !can_retime(f64::from(a), f64::from(b)) {
            return (0., 0.);
        }
        let drift = a.max(b) as f32 / a.min(b) as f32 - 1.;
        let grid = 1. - (drift - 0.035).max(0.) * 12.;
        let Some((Change(drop, _, left), Change(rise, _, right))) =
            self.changes[1].zip(next.changes[1])
        else {
            return (grid, 0.);
        };
        // One part makes room and the other sustains the beat. Compare
        // the bodies on either side of the swap, outside the dip itself.
        let space = ((85. - f32::from(drop.min(rise))) / 40.).clamp(0., 1.);
        let support = ((f32::from(drop.max(rise)) - 70.) / 25.).clamp(0., 1.);
        let gap = f32::from(left.abs_diff(right).saturating_sub(2)) / 8.;
        (grid, space * support * (1. - gap.min(1.)))
    }
}

impl Change {
    fn penalty(self, next: Self, aligned: bool) -> f32 {
        let Self(drop, upper, left) = self;
        let Self(rise, bright, right) = next;
        let style = phrase::style(
            f32::from(drop) * 0.01,
            f32::from(upper) * 0.01,
            f32::from(rise) * 0.01,
            left.saturating_sub(right) >= 2,
        );
        // Two dips can leave a hole even with matching five-second RMS.
        // Also check both upper bands: bass exchange alone cannot make
        // room for two sustained leads. These ratios are not vocal labels.
        let overlap = f32::from(drop.min(120) + rise.min(120)) / 100.;
        let space = (overlap - 1.25).abs() * 1.1 + (0.95 - overlap).max(0.) * 1.8;
        let collision = f32::from(upper.min(bright).saturating_sub(80).min(45)) * 0.018;
        let gap = left.abs_diff(right);
        let jump = f32::from(gap.min(12)) * 0.06 + f32::from(gap.saturating_sub(5).min(10)) * 0.10;
        let handoff = if aligned && style.is_some() { 0. } else { 0.35 };
        collision + space + handoff + jump
    }
}

// Keep this allocation-free. The greedy pass may compare half a million
// pairs for a thousand tracks. Empty confidence means a pre-upgrade row.
pub(crate) fn penalty(tempo: Option<(u32, u32)>, shape: Option<(Shape, Shape)>, bass: u8) -> f32 {
    let steady = shape.map(|(a, b)| a.steady && b.steady);
    let folded = tempo.is_some_and(|(a, b)| a.max(b) * 2 > a.min(b) * 3);
    let (pulse, matched, stretch) = if let Some((a, b)) = tempo {
        let (a, b) = (f64::from(a), f64::from(b));
        let drift = tempo_distance(a, b);
        let stretch = can_retime(a, b);
        let matched = drift <= MAX_DRIFT || stretch && steady == Some(true);
        // Half-time can line up naturally. Only similar direct pulses
        // qualify for pitch-preserving tempo correction.
        let drift = drift as f32;
        let cost = if stretch && steady == Some(true) {
            15. * drift
        } else if stretch && steady.is_none() {
            14. * drift + (drift - 0.02).max(0.) * 10.
        } else {
            16. * drift + ((drift - 0.02) * 32.).clamp(0., 1.25)
        };
        // Prefer a direct pulse when both options otherwise fit. A
        // drifting half-time match cannot use the tempo corrector.
        let octave = if folded && steady.is_some() { 0.23 } else { 0. };
        let jump = if steady.is_some() && drift > 0.08 {
            0.7
        } else {
            0.
        };
        (cost + octave + jump, matched, stretch)
    } else {
        (2., false, false)
    };
    // Two strong kick patterns are harder to blend without a shared grid.
    let conflict = if matched && steady != Some(false) {
        0.
    } else {
        f32::from(bass) * 0.012
    };
    let Some((mut old, mut new)) = shape else {
        return pulse + conflict;
    };
    // At 80 → 160 BPM, eight beats of the outgoing track occupy the
    // same time as sixteen beats of the incoming track. Do not compare
    // the two eight-beat windows or invent an unavailable longer one.
    if folded
        && old.steady
        && new.steady
        && let Some((a, b)) = tempo
    {
        let faster = if a > b { &mut old } else { &mut new };
        faster.changes = [faster.changes[1], None];
    }
    let mut first = None;
    let mut best = f32::INFINITY;
    for (exit, entry) in old.changes.into_iter().zip(new.changes) {
        let (Some(exit), Some(entry)) = (exit, entry) else {
            continue;
        };
        let cost = exit.penalty(entry, stretch && old.steady && new.steady);
        first.get_or_insert(cost);
        best = best.min(cost);
    }
    // Playback may only have room for the shorter option. A good long
    // window should not completely mask a bad short one.
    // Missing the sixteen-beat side of an octave match is weak evidence,
    // not a reason to prefer it over a measured direct match.
    let adjustment = match first {
        Some(short) => 0.5 * (best + short) - 0.8,
        None if folded && old.steady && new.steady => 0.6,
        None => 0.,
    };
    let confidence = if old.steady != new.steady {
        0.14
    } else if old.steady && matched {
        -0.16
    } else {
        0.
    };
    (pulse + conflict + adjustment + confidence).max(0.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(steady: bool, ratio: u8) -> Shape {
        Shape {
            steady,
            changes: [Some(Change(ratio, ratio, 8)), None],
        }
    }

    #[test]
    fn four_bar_fit_needs_direct_local_tempos_and_two_complete_windows() {
        let long = |ratio, level| Shape {
            steady: true,
            changes: [None, Some(Change(ratio, ratio, level))],
        };
        let old = long(40, 8);
        let new = long(100, 10);
        let close = Some((120, 122));
        assert_eq!(old.direct_fit(new, close), (1., 1.));
        assert_eq!(old.direct_fit(old, close), (1., 0.));
        assert_eq!(old.direct_fit(long(100, 18), close), (1., 0.));
        assert_eq!(old.direct_fit(shape(true, 100), close), (1., 0.));
        assert_eq!(old.direct_fit(shape(false, 100), close), (0., 0.));
        for tempo in [None, Some((60, 120)), Some((120, 60)), Some((120, 130))] {
            assert_eq!(old.direct_fit(new, tempo), (0., 0.));
        }
        let (grid, link) = old.direct_fit(new, Some((100, 108)));
        assert!(grid > 0. && grid < 1.);
        assert_eq!(link, 1.);
    }

    #[test]
    fn half_time_uses_equal_seconds_in_both_directions() {
        let slow = shape(true, 20);
        let fast = |short, long| Shape {
            steady: true,
            changes: [Some(Change(short, short, 8)), Some(Change(long, long, 8))],
        };
        let good = fast(20, 100);
        let bad = fast(100, 20);
        let score = |a, b, x, y| penalty(Some((a, b)), Some((x, y)), 60);
        assert!(score(80, 160, slow, good) < score(80, 160, slow, bad));
        assert!(score(160, 80, good, slow) < score(160, 80, bad, slow));
    }

    #[test]
    fn account_for_the_incoming_upper_band_and_a_shorter_overlap() {
        let old = Shape {
            steady: true,
            changes: [Some(Change(100, 100, 8)); 2],
        };
        let score = |upper, level| {
            let new = Shape {
                steady: true,
                changes: [Some(Change(100, upper, level)), Some(Change(100, 100, 8))],
            };
            penalty(Some((120, 120)), Some((old, new)), 60)
        };
        assert!(score(60, 8) < score(100, 8));
        assert!(score(100, 8) < score(100, 19));
    }

    #[test]
    fn a_slow_four_bar_build_needs_the_full_playback_window() {
        // One beat per 710 ms, about 84 BPM.
        let levels: Vec<_> = (0..1200)
            .map(|i| if i % 71 == 0 { 9000. } else { 1000. })
            .collect();
        let inspect = |n, tail| {
            measure(
                &levels[..n],
                &[0.; 1200][..n],
                &[0.; 1200][..n],
                tail,
                9000.,
            )
        };
        for tail in [true, false] {
            let (tempo, shape) = inspect(1200, tail);
            assert_eq!(tempo, Some(85));
            assert!(shape.steady);
            assert!(shape.changes.iter().all(Option::is_some));
            assert!(inspect(1000, tail).1.changes[1].is_none());
        }
    }

    #[test]
    fn pitch_preserving_correction_requires_two_stable_direct_grids() {
        let regular = shape(true, 100);
        let compare = |from, to, entry| penalty(Some((from, to)), Some((regular, entry)), 70);
        let near = compare(125, 132, regular);
        assert!(compare(75, 75, regular) < compare(75, 150, regular));
        assert!(near < compare(125, 132, shape(false, 100)));
        assert!(near < compare(125, 136, regular));
        assert!(compare(75, 150, regular) < near);
        assert!(compare(75, 160, regular) > near);
    }

    #[test]
    fn prefer_one_active_section_over_a_double_drop_or_a_collision() {
        let score = |a, b| penalty(Some((120, 120)), Some((shape(true, a), shape(true, b))), 60);
        assert!(score(30, 100) < score(30, 30));
        assert!(score(100, 30) < score(100, 100));
        assert!(score(30, 100) < score(100, 100));
    }
}
