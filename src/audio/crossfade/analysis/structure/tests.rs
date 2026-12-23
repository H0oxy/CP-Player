use super::*;

fn pulse(period: usize, phase: usize) -> Rhythm {
    let hits: Vec<_> = (phase..2100).step_by(period).collect();
    Rhythm {
        beat: period as f64,
        accents: vec![1.; hits.len()],
        hits,
    }
}

fn edge(period: usize) -> Edge<'static> {
    let levels: Vec<_> = (0..2100)
        .map(|i| {
            if (i + period - 10) % period < 8 {
                4000.
            } else {
                1200.
            }
        })
        .collect();
    Edge {
        pcm: &[],
        bass: levels.clone(),
        treble: levels.clone(),
        levels,
        quiet: 0,
    }
}

#[test]
fn a_new_beat_after_a_long_irregular_opening_needs_sustained_support() {
    let mut e = edge(50);
    e.levels[..1510].fill(2000.);
    e.bass[..1510].fill(1400.);
    e.treble[..1510].fill(480.);
    e.levels[1300..1510].fill(700.);
    e.bass[1300..1510].fill(100.);
    let at = restart(&e).unwrap();
    assert!(at.abs_diff(1510) < 10);
    e.bass[1540..].fill(65.);
    assert!(restart(&e).is_none());
    assert!(restart(&edge(40)).is_none());
}

#[test]
fn skip_a_hook_only_when_it_repeats_and_the_first_match_is_missing() {
    let mut e = edge(50);
    let b = pulse(50, 10);
    assert_eq!(
        landmarks(&e, Some(&b), false),
        [(410, Section::Hook), (810, Section::Hook)]
    );
    assert!(landmarks(&e, Some(&b), true).is_empty());
    e.levels[400..800].fill(900.);
    e.bass[400..800].fill(320.);
    assert!(landmarks(&e, Some(&b), false).is_empty());
}

#[test]
fn the_same_bpm_with_shifted_bright_accents_is_a_weaker_fit() {
    let mut e = edge(50);
    let mut b = edge(50);
    e.treble.rotate_left(25);
    let good = pattern(&e, &e, 1010, 1010, 16, [50., 50.]);
    let other = pattern(&e, &b, 1010, 1010, 16, [50., 50.]);
    assert!(good > other + 0.15);
    b.treble.rotate_left(25);
    assert_eq!(pattern(&e, &b, 1010, 1010, 16, [50., 50.]), good);
}

#[test]
fn a_bridge_requires_a_change_of_instruments_and_measured_hits_after_the_break() {
    let mut b = pulse(50, 10);
    b.hits.retain(|i| !(810..1510).contains(i));
    let mut e = edge(50);
    assert!(landmarks(&e, Some(&b), true).is_empty());
    e.bass[810..1510].fill(80.);
    assert_eq!(landmarks(&e, Some(&b), true), [(1510, Section::Bridge)]);
    b.hits.retain(|&h| h < 1550);
    assert!(landmarks(&e, Some(&b), true).is_empty());
}
