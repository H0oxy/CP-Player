//! A repeating pattern of three eighth notes can pull autocorrelation
//! toward two thirds of the pulse. Look for an underlying beat shared
//! by multiple bands before changing the estimate.
use super::{Rhythm, TAU, measured};

type Peak = (usize, f64);
pub(super) const MIN_HOPS: usize = 800;

struct Grid {
    bpm: f64,
    // Phase coherence on the beat, eighths and sixteenths.
    strength: [f64; 3],
    subdivision: f64,
}

impl Grid {
    fn fit(peaks: &[Peak], bpm: f64) -> Self {
        let period = 6000. / bpm;
        let mut sums = [[0f64; 2]; 3];
        let mut total = 0.;
        for &(at, weight) in peaks {
            let (mut y, mut x) = (TAU * at as f64 / period).sin_cos();
            for bin in &mut sums {
                bin[0] += weight * x;
                bin[1] += weight * y;
                (x, y) = (x * x - y * y, 2. * x * y);
            }
            total += weight;
        }
        let [x, y] = sums[2];
        Self {
            bpm,
            strength: sums.map(|[x, y]| x.hypot(y) / total.max(f64::EPSILON)),
            subdivision: y.atan2(x).rem_euclid(TAU) * period / (4. * TAU),
        }
    }

    fn score(&self) -> f64 {
        let [beat, eighths, sixteenths] = self.strength;
        // Alternating offbeats can cancel most of the first component.
        0.6 * beat + eighths + sixteenths
    }
}

fn support(peaks: &[Peak]) -> f64 {
    // Effective sample count. A handful of loud accents and many small
    // fluctuations cannot establish the phase of a whole passage.
    let total: f64 = peaks.iter().map(|p| p.1).sum();
    let energy: f64 = peaks.iter().map(|p| p.1 * p.1).sum();
    total * total / energy.max(f64::EPSILON)
}

pub(super) fn plausible(peaks: &[Peak], bpm: f64) -> bool {
    // Random phases contribute one unit of expected power per bin.
    // Require four times that total for a pulse inferred from peaks alone.
    power(peaks, bpm) >= 12.
}

pub(super) fn power(peaks: &[Peak], bpm: f64) -> f64 {
    let fit = Grid::fit(peaks, bpm);
    support(peaks) * fit.strength.iter().map(|x| x * x).sum::<f64>()
}

pub(super) fn choose(
    peaks: &[Peak],
    bands: &[Vec<Peak>; 3],
    n: usize,
    prior: Option<Rhythm>,
) -> Option<Rhythm> {
    let count = support(peaks);
    if n < MIN_HOPS || count < 20. {
        return prior;
    }
    if let Some(grid) = confirm(peaks, bands, n, count, prior.as_ref()) {
        return Some(grid);
    }
    // Even a dense autocorrelation peak can be accidental. Require
    // its phase to persist in the combined attacks or at least one band.
    prior.filter(|old| {
        let bpm = 6000. / old.beat;
        let fit = Grid::fit(peaks, bpm);
        fit.score() >= 0.55
            || fit.strength[0] >= 0.3
            || bands.iter().any(|b| Grid::fit(b, bpm).score() >= 0.6)
    })
}

fn confirm(
    peaks: &[Peak],
    bands: &[Vec<Peak>; 3],
    n: usize,
    count: f64,
    prior: Option<&Rhythm>,
) -> Option<Rhythm> {
    let best = |a: &Grid, b: &Grid| a.score().total_cmp(&b.score());
    let coarse = (60..=200)
        .map(|i| Grid::fit(peaks, f64::from(i)))
        .max_by(best)?;
    let fit = (-5..=5)
        .map(|i| Grid::fit(peaks, (coarse.bpm + f64::from(i) / 10.).clamp(60., 200.)))
        .max_by(best)?;
    // A short, irregular series can line up by chance at one of many
    // trial tempos. Require at least four times the RMS vector length
    // expected for random phases on one subdivision.
    let strength = fit.strength[1].max(fit.strength[2]);
    if fit.score() < 0.9 || fit.strength[2] < 0.35 || count * strength.powi(2) < 16. {
        return None;
    }
    let beat = 6000. / fit.bpm;
    // Never disturb a supported grid just to rename half/double time.
    if let Some(old) = prior
        && super::super::tempo_distance(old.beat, beat) <= super::super::MAX_DRIFT
        && old.hits.last()? - old.hits[0] >= n / 2
    {
        return None;
    }
    // A competing hi-hat can dominate the aggregate. Ask each band
    // independently and retain the current pulse in a close contest.
    let agree = bands
        .iter()
        .filter(|onsets| {
            if support(onsets) < 12. {
                return false;
            }
            let score = Grid::fit(onsets, fit.bpm).score();
            score >= 0.8
                && prior.is_none_or(|old| {
                    let previous = Grid::fit(onsets, 6000. / old.beat).score();
                    score > 1.25 * previous
                })
        })
        .count();
    if agree < 2 {
        return None;
    }
    // Choose the most strongly accented of the four possible phases.
    // Only actual attacks become anchors. Do not fill missing beats.
    let mut votes = [0.; 4];
    let quarter = beat / 4.;
    for &(at, weight) in peaks {
        let slot = (at as f64 - fit.subdivision) / quarter;
        if (slot - slot.round()).abs() * quarter <= 2.4 {
            votes[(slot.round() as i32).rem_euclid(4) as usize] += weight;
        }
    }
    let (index, weight) = votes
        .into_iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    if weight < 0.25 * peaks.iter().map(|p| p.1).sum::<f64>() {
        return None;
    }
    let phase = fit.subdivision + index as f64 * quarter;
    let grid = measured(peaks, n, beat, phase, 0.)?;
    let span = grid.hits.last()? - grid.hits[0];
    // A partially visible final period need not contain a whole attack.
    let required = (0.5 * n as f64 / beat).floor() as usize;
    (span >= 2 * n / 3 && grid.hits.len() >= required).then_some(grid)
}

#[test]
fn dense_autocorrelation_needs_a_consistent_phase_in_the_measured_attacks() {
    // The full-band envelope proposed one hit every 500 ms. Other
    // attacks drift through all phases of that period in every band.
    let prior = || Rhythm {
        beat: 50.,
        hits: (10..1200).step_by(50).collect(),
        accents: vec![1.; 24],
    };
    let peaks: Vec<_> = (0..100).map(|i| (i * 12 + i * i % 7, 1.)).collect();
    let bands = std::array::from_fn(|_| peaks.clone());
    assert!(choose(&peaks, &bands, 1200, Some(prior())).is_none());
    let hits: Vec<_> = prior().hits.into_iter().map(|at| (at, 1.)).collect();
    let bands = std::array::from_fn(|_| hits.clone());
    let good = choose(&hits, &bands, 1200, Some(prior())).unwrap();
    assert_eq!(good.hits, prior().hits);
}
