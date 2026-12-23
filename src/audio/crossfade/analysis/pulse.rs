//! Recover a shared pulse when changing instrumentation masks the beat
//! in a single amplitude envelope. All times are in 10 ms hops.
use super::{Rhythm, rhythm};
use std::f64::consts::TAU;

mod grid;

pub(super) fn detect(levels: &[f32], bass: &[f32], treble: &[f32]) -> Option<Rhythm> {
    if levels.len() < 500 {
        return rhythm(levels).or_else(|| rhythm(bass));
    }
    inspect(levels, bass, treble).0
}

// Keep the attacks only while checking candidate tempos for a playlist.
// Playback takes the grid as before and drops the attacks immediately.
pub(crate) struct Attacks(Vec<(usize, f64)>);

impl Attacks {
    pub(crate) fn supports(&self, bpm: u32, minimum: f64) -> bool {
        // Account for rounding to integer BPM over up to 24 seconds.
        self.0.len() >= 7
            && [0., -0.4, 0.4]
                .into_iter()
                .any(|offset| grid::power(&self.0, f64::from(bpm) + offset) >= minimum)
    }
}

pub(super) fn inspect(levels: &[f32], bass: &[f32], treble: &[f32]) -> (Option<Rhythm>, Attacks) {
    let n = levels.len();
    let direct = rhythm(levels).or_else(|| rhythm(bass));
    if n < 7 || (n < grid::MIN_HOPS && direct.is_some()) {
        return (direct, Attacks(Vec::new()));
    }
    let mut flux = vec![0f32; n];
    let mut rises = vec![0f32; n];
    // Log ratios let a quiet hi-hat corroborate a louder kick without
    // allowing room noise or one very large transient to dominate.
    let bands = [levels, bass, treble].map(|band| {
        rises.fill(0.);
        let floor = (band.iter().sum::<f32>() * 0.25 / n as f32).max(32.);
        for (i, w) in band.windows(4).enumerate() {
            let gain = (w[2] + w[3] + floor) / (w[0] + w[1] + floor);
            if gain > 1.12 {
                rises[i + 2] = (gain.ln() - 0.11).min(1.7);
                flux[i + 2] += rises[i + 2];
            }
        }
        peaks(&rises, 0.07)
    });
    let peaks = peaks(&flux, 0.24);
    if n < 500 {
        return (direct, Attacks(peaks));
    }
    let direct = direct.or_else(|| dominant(&peaks, n));
    let grid = grid::choose(&peaks, &bands, n, direct);
    (grid, Attacks(peaks))
}

fn peaks(flux: &[f32], threshold: f32) -> Vec<(usize, f64)> {
    (3..flux.len() - 3)
        .filter(|&i| {
            let x = flux[i];
            x > threshold
                && flux[i - 3..i].iter().all(|&y| x > y)
                && flux[i + 1..=i + 3].iter().all(|&y| x >= y)
        })
        .map(|i| (i, flux[i] as f64))
        .collect()
}

fn dominant(peaks: &[(usize, f64)], n: usize) -> Option<Rhythm> {
    if peaks.len() < 8 {
        return None;
    }
    // Fit a repeating grid to attacks, irrespective of how many beats
    // are missing between them. The vector angle gives its phase.
    let fit = |bpm: f64| {
        let period = 6000. / bpm;
        let (mut x, mut y) = (0., 0.);
        for &(i, w) in peaks {
            let (s, c) = (TAU * i as f64 / period).sin_cos();
            x += w * c;
            y += w * s;
        }
        (x.hypot(y), bpm, y.atan2(x).rem_euclid(TAU) * period / TAU)
    };
    let coarse = (60..=200)
        .map(|i| fit(i as f64))
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    let (weight, bpm, phase) = (-5..=5)
        .map(|i| fit((coarse.1 + i as f64 / 10.).clamp(60., 200.)))
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    let total = peaks.iter().map(|p| p.1).sum::<f64>();
    if weight < 0.30 * total || !grid::plausible(peaks, bpm) {
        return None;
    }
    let beat = 6000. / bpm;
    let threshold = (0.12 * weight * beat / n as f64).max(0.08);
    measured(peaks, n, beat, phase, threshold)
}

fn measured(
    peaks: &[(usize, f64)],
    n: usize,
    beat: f64,
    phase: f64,
    threshold: f64,
) -> Option<Rhythm> {
    let (mut hits, mut accents) = (Vec::new(), Vec::new());
    for &(i, w) in peaks {
        let delta = (i as f64 - phase + beat * 0.5).rem_euclid(beat) - beat * 0.5;
        if delta.abs() <= 2.4 && w >= threshold {
            if hits.last().is_some_and(|&last| i - last < 5) {
                if w as f32 <= *accents.last().unwrap() {
                    continue;
                }
                hits.pop();
                accents.pop();
            }
            hits.push(i);
            accents.push(w as f32);
        }
    }
    let span = hits.last()? - hits.first()?;
    if hits.len() < 7 || span < n / 2 || ((hits.len() - 1) as f64) * beat < 0.48 * span as f64 {
        return None;
    }
    let peak = accents.iter().copied().fold(0., f32::max);
    for x in &mut accents {
        *x /= peak;
    }
    Some(Rhythm {
        beat,
        hits,
        accents,
    })
}

#[test]
fn a_repeating_treble_attack_can_support_a_beat_but_a_short_run_cannot() {
    let mut edge = super::Edge {
        pcm: &[],
        levels: vec![3000.; 1400],
        bass: vec![1800.; 1400],
        treble: vec![90.; 1400],
        quiet: 0,
    };
    for i in (12..1400).step_by(48) {
        edge.treble[i..i + 3].fill(580.);
    }
    let beat = edge.rhythm().unwrap();
    assert_eq!(beat.bpm(), 125);
    assert!(beat.hits.iter().all(|i| i % 48 == 12));
    edge.treble[600..].fill(90.);
    assert!(edge.rhythm().is_none());
}

#[test]
fn two_bands_can_disambiguate_dotted_accents_but_one_is_not_enough() {
    let mut levels = vec![200.; 2400];
    let mut bass = vec![110.; 2400];
    let mut treble = vec![90.; 2400];
    // The strongest level spikes repeat every three eighth notes.
    for i in (10..2400).step_by(75) {
        levels[i..i + 2].fill(2000.);
    }
    for (j, i) in (10..2400).step_by(25).enumerate() {
        let weight = if j % 2 == 0 { 460. } else { 310. };
        bass[i..i + 2].fill(weight);
        treble[i..i + 2].fill(weight);
    }
    assert_eq!(rhythm(&levels).unwrap().bpm(), 80);
    let grid = detect(&levels, &bass, &treble).unwrap();
    assert_eq!(grid.bpm(), 120);
    assert!(grid.hits.into_iter().eq((10..2400).step_by(50)));
    bass.fill(110.);
    assert_eq!(detect(&levels, &bass, &treble).unwrap().bpm(), 80);
}

#[test]
fn half_time_anchors_survive_a_faster_subdivision() {
    let mut slow = vec![200.; 2400];
    let mut fast = vec![110.; 2400];
    for i in (10..2400).step_by(100) {
        slow[i..i + 2].fill(2000.);
    }
    for (j, i) in (10..2400).step_by(25).enumerate() {
        fast[i..i + 2].fill(if j % 2 == 0 { 460. } else { 310. });
    }
    let original = rhythm(&slow).unwrap();
    let grid = detect(&slow, &fast, &fast).unwrap();
    assert_eq!(grid.bpm(), 60);
    assert_eq!(grid.hits, original.hits);
    assert_eq!(grid.accents, original.accents);
}

#[test]
fn irregular_attacks_shared_by_every_band_do_not_establish_a_grid() {
    let mut levels = vec![200.; 800];
    // Nine of these unrelated attacks happen to line up near 116 BPM.
    for i in [
        10, 63, 79, 128, 134, 182, 221, 272, 323, 334, 353, 364, 387, 418, 447, 491, 516, 553, 593,
        618, 644, 674, 697, 709, 722, 758,
    ] {
        levels[i..i + 2].fill(820.);
    }
    assert!(detect(&levels, &levels, &levels).is_none());
    // The single-frequency fallback also used to find 127 BPM in
    // eight coincidental hits from this second, unrelated sequence.
    levels.fill(200.);
    for i in [
        10, 64, 84, 138, 158, 173, 207, 262, 316, 357, 366, 373, 407, 437, 466, 499, 545, 592, 645,
        678, 734, 782,
    ] {
        levels[i..i + 2].fill(820.);
    }
    assert!(detect(&levels, &levels, &levels).is_none());
}
