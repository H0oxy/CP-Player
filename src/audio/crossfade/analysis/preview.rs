//! Cheap estimates for ordering a playlist. Measure the two candidate
//! exchange lengths once per edge. Only playback chooses exact samples.
use super::{MAX_DRIFT, can_retime, edge_rhythm, phrase, tempo_distance};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Shape {
    steady: bool,
    // At 8 and 16 beats, respectively. Missing windows are never padded.
    changes: [Option<Change>; 2],
}

// Sustained and upper-band ratios (percent of the body) and attenuation
// of the body relative to the recording's peak (dB).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Change(u8, u8, u8);

pub(crate) fn measure(
    levels: &[f32],
    bass: &[f32],
    treble: &[f32],
    tail: bool,
    reference: f32,
) -> (Option<u32>, Shape) {
    let grid = edge_rhythm(levels, bass, treble);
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
    (grid.map(|g| g.bpm()), Shape { steady, changes })
}

// Keep this allocation-free. The greedy pass may compare half a million
// pairs for a thousand tracks. Empty confidence means a pre-upgrade row.
pub(crate) fn penalty(tempo: Option<(u32, u32)>, shape: Option<(Shape, Shape)>, bass: u8) -> f32 {
    let steady = shape.map(|(a, b)| a.steady && b.steady);
    let (tempo, matched, stretch) = if let Some((a, b)) = tempo {
        let (a, b) = (f64::from(a), f64::from(b));
        let drift = tempo_distance(a, b);
        let stretch = can_retime(a, b);
        let matched = drift <= MAX_DRIFT || stretch && steady == Some(true);
        // Half-time can line up naturally. Only similar direct pulses
        // qualify for pitch-preserving tempo correction.
        let drift = drift as f32;
        let cost = if stretch && steady == Some(true) {
            10. * drift
        } else if stretch && steady.is_none() {
            14. * drift + (drift - 0.02).max(0.) * 10.
        } else {
            16. * drift + ((drift - 0.02) * 32.).clamp(0., 1.25)
        };
        (cost, matched, stretch)
    } else {
        (2., false, false)
    };
    // Two strong kick patterns are harder to blend without a shared grid.
    let conflict = if matched && steady != Some(false) {
        0.
    } else {
        f32::from(bass) * 0.012
    };
    let Some((old, new)) = shape else {
        return tempo + conflict;
    };
    let mut best = f32::INFINITY;
    for (exit, entry) in old.changes.into_iter().zip(new.changes) {
        let (Some(Change(drop, upper, left)), Some(Change(rise, _, body))) = (exit, entry) else {
            continue;
        };
        let gap = left.abs_diff(body);
        let style = phrase::style(
            f32::from(drop) * 0.01,
            f32::from(upper) * 0.01,
            f32::from(rise) * 0.01,
            left.saturating_sub(body) >= 2,
        );
        // A release can make room for a strong opening. Two simultaneous
        // dips leave a hole and two full sections compete for space.
        let overlap = f32::from(drop.min(120) + rise.min(120)) / 100.;
        let space = (overlap - 1.25).abs() * 1.6;
        let handoff = if stretch && steady == Some(true) && style.is_some() {
            0.
        } else {
            0.35
        };
        best = best.min(space + handoff + f32::from(gap.saturating_sub(6)) * 0.10);
    }
    // Center this term on the neutral estimate for older cache entries
    // so using better measurements does not favor unmeasured neighbors.
    let adjustment = if best.is_finite() { best - 0.7 } else { 0. };
    (tempo + conflict + adjustment).max(0.)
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
