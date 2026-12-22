//! Recover a shared pulse when changing instrumentation masks the beat
//! in a single amplitude envelope. All times are in 10 ms hops.
use super::Rhythm;
use std::f64::consts::TAU;

pub(super) fn detect(levels: &[f32], bass: &[f32], treble: &[f32]) -> Option<Rhythm> {
    let n = levels.len();
    if n < 500 {
        return None;
    }
    let mut flux = vec![0f32; n];
    // Log ratios let a quiet hi-hat corroborate a louder kick without
    // allowing room noise or one very large transient to dominate.
    for band in [levels, bass, treble] {
        let floor = (band.iter().sum::<f32>() * 0.25 / n as f32).max(32.);
        for (i, w) in band.windows(4).enumerate() {
            let gain = (w[2] + w[3] + floor) / (w[0] + w[1] + floor);
            if gain > 1.12 {
                flux[i + 2] += (gain.ln() - 0.11).min(1.7);
            }
        }
    }
    let peaks: Vec<_> = (3..n - 3)
        .filter(|&i| {
            let x = flux[i];
            x > 0.24
                && flux[i - 3..i].iter().all(|&y| x > y)
                && flux[i + 1..=i + 3].iter().all(|&y| x >= y)
        })
        .map(|i| (i, flux[i] as f64))
        .collect();
    if peaks.len() < 8 {
        return None;
    }
    // Fit a repeating grid to attacks, irrespective of how many beats
    // are missing between them. The vector angle gives its phase.
    let fit = |bpm: f64| {
        let period = 6000. / bpm;
        let (mut x, mut y) = (0., 0.);
        for &(i, w) in &peaks {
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
    if weight < 0.30 * total {
        return None;
    }
    let beat = 6000. / bpm;
    let (mut hits, mut accents) = (Vec::new(), Vec::new());
    let threshold = (0.12 * weight * beat / n as f64).max(0.08);
    for &(i, w) in &peaks {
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
