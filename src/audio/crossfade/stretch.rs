//! Offline WSOLA for small tempo changes to the outgoing stereo tail.
use super::{FRAME, RATE};
use std::collections::VecDeque;

const INTRO: usize = RATE / 25; // Keep 40 ms identical to the running decoder.
const HOP: usize = RATE * 30 / 1000;
const OVERLAP: usize = RATE / 100;
const SEARCH: usize = RATE * 12 / 1000;
// Leave space for the search radius and up to 10% drift to the next attack.
const GUARD: usize = RATE * 20 / 1000;

fn stereo([a, b, c, d]: [u8; FRAME]) -> [f32; 2] {
    [
        i16::from_le_bytes([a, b]) as f32,
        i16::from_le_bytes([c, d]) as f32,
    ]
}

// Keep sharp attacks out of the overlap, including hits in just one channel.
// Compare 2 ms peaks with the preceding 12 ms to ignore steady low notes.
fn attacks(signal: &[[f32; 2]]) -> Vec<usize> {
    const BLOCK: usize = RATE / 500;
    let peaks: Vec<_> = signal
        .chunks(BLOCK)
        .map(|block| block.iter().flatten().map(|x| x.abs()).fold(0., f32::max))
        .collect();
    peaks
        .windows(7)
        .enumerate()
        .filter_map(|(i, w)| {
            let gate = 2.5 * w[..6].iter().copied().fold(128., f32::max);
            if w[6] <= gate {
                return None;
            }
            let start = (i + 6) * BLOCK;
            let onset = signal[start..]
                .iter()
                .position(|[l, r]| l.abs().max(r.abs()) > gate)?;
            Some(start + onset)
        })
        .collect()
}

// One displacement for both channels. A small timing penalty breaks ties on
// periodic notes and silence. Refine the coarse search at sample resolution.
fn nearest(signal: &[[f32; 2]], natural: usize, target: usize, radius: usize) -> usize {
    let reference = &signal[natural..natural + OVERLAP];
    let cost = |at: usize, step| {
        let mut delta = 0.;
        let mut power = 1.;
        for (&[l, r], &[x, y]) in reference.iter().zip(&signal[at..]).step_by(step) {
            delta += (l - x) * (l - x) + (r - y) * (r - y);
            power += l * l + r * r + x * x + y * y;
        }
        let drift = at.abs_diff(target) as f32 / radius as f32;
        let penalty = if step == 1 { 0.002 } else { 0.04 };
        delta / power + penalty * drift * drift
    };
    let coarse = (target - radius..=target + radius)
        .step_by(4)
        .map(|at| (at, cost(at, 4)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap()
        .0;
    (coarse - 3..=coarse + 3)
        .map(|at| (at, cost(at, 1)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap()
        .0
}

pub(super) fn stretch(pcm: &[[u8; FRAME]], frames: usize) -> VecDeque<u8> {
    let ratio = frames as f64 / pcm.len() as f64;
    if frames == pcm.len() || frames < RATE / 5 || !(0.9..=1.1).contains(&ratio) {
        let mut bytes = pcm.as_flattened().to_vec();
        bytes.resize(frames * FRAME, 0);
        return bytes.into();
    }

    let signal: Vec<_> = pcm.iter().copied().map(stereo).collect();
    let mut out = Vec::with_capacity(frames * FRAME);
    let mut source = 0;
    let mut first = INTRO;
    for anchor in attacks(&signal).into_iter().chain([pcm.len()]) {
        let projected = (anchor as f64 * ratio).round() as usize;
        // An attack too close to either edge shares that edge's exact copy.
        if projected < INTRO + OVERLAP + GUARD {
            first = first.max(anchor + GUARD);
            continue;
        }
        let tail = projected + 2 * GUARD + OVERLAP > frames;
        let end = if tail {
            frames - (pcm.len() - anchor)
        } else {
            projected
        };
        if end < first + OVERLAP + GUARD {
            continue;
        }
        // Work back from the next attack. Allow about 1 ms of phase
        // alignment to keep a sustained note under the hit from cancelling.
        // The last splice must deliver the exact requested length.
        let last = end - GUARD - OVERLAP;
        for remaining in (0..=(last - first) / HOP).rev() {
            let at = last - remaining * HOP;
            let natural = source + (at - out.len() / FRAME);
            out.extend_from_slice(pcm[source..natural].as_flattened());
            let next = if remaining == 0 {
                let target = anchor - GUARD - OVERLAP;
                if tail {
                    target
                } else {
                    nearest(&signal, natural, target, RATE / 1000)
                }
            } else {
                nearest(
                    &signal,
                    natural,
                    (at as f64 / ratio).round() as usize,
                    SEARCH,
                )
            };
            for i in 0..OVERLAP {
                let t = i as f32 / (OVERLAP - 1) as f32;
                let weight = t * t * (3. - 2. * t);
                for (a, b) in signal[natural + i].into_iter().zip(signal[next + i]) {
                    let sample = (a + weight * (b - a)).round() as i16;
                    out.extend_from_slice(&sample.to_le_bytes());
                }
            }
            source = next + OVERLAP;
        }
        if tail {
            break;
        }
        first = end + GUARD;
    }
    out.extend_from_slice(pcm[source..].as_flattened());
    debug_assert_eq!(out.len(), frames * FRAME);
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(l: i16, r: i16) -> [u8; FRAME] {
        let [a, b] = l.to_le_bytes();
        let [c, d] = r.to_le_bytes();
        [a, b, c, d]
    }

    #[test]
    fn drum_attacks_land_once_on_the_new_grid_in_both_directions() {
        for (from, to) in [(90, 84), (175, 174), (84, 90)] {
            let mut pcm = vec![frame(100, -100); RATE * 3];
            let frames = pcm.len() * from / to;
            let hit = frame(100, i16::MIN);
            let width = RATE / 100;
            let mut expected = Vec::new();
            for beat in 0.. {
                let at = RATE * 17 / 100 + beat * RATE * 60 / from;
                if at + width > pcm.len() {
                    break;
                }
                pcm[at..at + width].fill(hit);
                let projected = (at as f64 * frames as f64 / pcm.len() as f64).round() as usize;
                expected.push(projected);
            }
            let mut bytes = stretch(&pcm, frames);
            assert_eq!(bytes.len(), frames * FRAME);
            let output = bytes.make_contiguous().as_chunks::<FRAME>().0;
            for &at in &expected {
                assert!(output[at..at + width].iter().all(|&f| f == hit));
            }
            assert_eq!(
                output.iter().filter(|&&f| f != frame(100, -100)).count(),
                expected.len() * width
            );
        }
    }

    #[test]
    fn keep_late_handoff_and_boundary_attacks_byte_exact() {
        let mut pcm = vec![[0; FRAME]; RATE * 2];
        for (i, sample) in pcm[..INTRO].iter_mut().enumerate() {
            *sample = frame(i as i16, -(i as i16));
        }
        let early = RATE * 60 / 1000;
        let late = RATE * 2 - RATE * 25 / 1000;
        pcm[early] = frame(i16::MAX, 0);
        pcm[late] = frame(0, i16::MIN);
        for frames in [pcm.len(), pcm.len() * 90 / 84, pcm.len() * 84 / 90] {
            let mut bytes = stretch(&pcm, frames);
            let output = bytes.make_contiguous().as_chunks::<FRAME>().0;
            assert_eq!(output.len(), frames);
            assert_eq!(&output[..=early], &pcm[..=early]);
            let final_hit = frames - (pcm.len() - late);
            assert_eq!(&output[final_hit..], &pcm[late..]);
            assert!(
                output[early + 1..final_hit]
                    .iter()
                    .all(|&f| f == [0; FRAME])
            );
        }
    }

    #[test]
    fn a_sustained_note_does_not_cancel_just_before_the_drums() {
        let step = std::f64::consts::TAU * 660. / RATE as f64;
        let beat = RATE * 60 / 90;
        let pcm: Vec<_> = (0..RATE * 5)
            .map(|i| {
                let note = ((i as f64 * step).sin() * 2800.) as i16;
                let kick = if i % beat < 200 { 18000 } else { 0 };
                frame(note + kick, note)
            })
            .collect();
        let mut bytes = stretch(&pcm, pcm.len() * 90 / 84);
        let output = bytes.make_contiguous().as_chunks::<FRAME>().0;
        for i in 1..8 {
            let at = i * RATE * 60 / 84;
            let middle = at - GUARD - OVERLAP / 2;
            let window = &output[middle - 50..middle + 50];
            let rms = (window.iter().map(|&f| stereo(f)[1].powi(2)).sum::<f32>() / 100.).sqrt();
            assert!(rms > 1650., "beat {i} rms {rms}");
            let attacks = &output[at - 50..at + 50];
            assert!(attacks.iter().any(|&f| stereo(f)[0] > 14000.));
        }
    }

    #[test]
    fn keep_pitch_and_stereo_phase_without_clicks_at_the_splices() {
        use std::f64::consts::TAU;
        // The channels cancel in mono, so a mono-only matcher would be blind.
        for (hz, from, to) in [(440, 90, 84), (440, 84, 90), (60, 175, 174)] {
            let step = hz as f64 * TAU / RATE as f64;
            let pcm: Vec<_> = (0..RATE * 5)
                .map(|i| {
                    let v = ((i as f64 * step).sin() * 15000.).round() as i16;
                    frame(v, -v)
                })
                .collect();
            let frames = pcm.len() * from / to;
            let mut bytes = stretch(&pcm, frames);
            let mut prev = 0.;
            let mut cycles = 0;
            for &f in bytes.make_contiguous().as_chunks::<FRAME>().0 {
                let [l, r] = stereo(f);
                assert_eq!(l, -r);
                assert!((l - prev).abs() <= 15000. * step as f32 + 110.);
                if prev <= 0. && l > 0. {
                    cycles += 1;
                }
                prev = l;
            }
            assert!((cycles as f64 - hz as f64 * frames as f64 / RATE as f64).abs() <= 1.);
        }
    }
}
