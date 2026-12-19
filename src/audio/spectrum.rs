//! Five stereo RMS bands in dBFS, evaluated only when the widget requests them.
use super::{RATE, WINDOW};
use std::{f32::consts::TAU, sync::LazyLock};

// Packing L + iR into one FFT keeps stereo energy even when L and R cancel.
// The sum of the powers at k and -k cancels the cross terms.
pub(super) fn bands(frames: &[[i16; 2]; WINDOW]) -> Vec<f32> {
    static HANN: LazyLock<[f32; WINDOW]> = LazyLock::new(|| {
        std::array::from_fn(|i| 0.5 - 0.5 * (TAU * i as f32 / WINDOW as f32).cos())
    });
    static ROOTS: LazyLock<[[f32; 2]; WINDOW / 2]> = LazyLock::new(|| {
        std::array::from_fn(|i| {
            let (s, c) = (-TAU * i as f32 / WINDOW as f32).sin_cos();
            [c, s]
        })
    });
    let mut sum = [0i32; 2];
    for &[l, r] in frames {
        sum[0] += i32::from(l);
        sum[1] += i32::from(r);
    }
    let mean = sum.map(|v| v as f32 / WINDOW as f32);
    let mut x = [[0f32; 2]; WINDOW];
    // Radix-2 FFT with bit-reversed input and a periodic Hann window.
    for (i, &[l, r]) in frames.iter().enumerate() {
        let j = i.reverse_bits() >> (usize::BITS - WINDOW.ilog2());
        let w = HANN[i] / 32768.;
        x[j] = [(f32::from(l) - mean[0]) * w, (f32::from(r) - mean[1]) * w];
    }
    let mut width = 2;
    while width <= WINDOW {
        for chunk in x.chunks_exact_mut(width) {
            let (left, right) = chunk.split_at_mut(width / 2);
            for (j, (a, b)) in left.iter_mut().zip(right).enumerate() {
                let [c, s] = ROOTS[j * (WINDOW / width)];
                let [u, v] = *a;
                let re = c * b[0] - s * b[1];
                let im = s * b[0] + c * b[1];
                *a = [u + re, v + im];
                *b = [u - re, v - im];
            }
        }
        width *= 2;
    }
    let mut power = [0f32; 5];
    let energy = |[a, b]: [f32; 2]| a * a + b * b;
    for k in 1..WINDOW / 2 {
        let band = match k * RATE / WINDOW {
            0..160 => 0,
            160..500 => 1,
            500..1800 => 2,
            1800..5200 => 3,
            5200..18000 => 4,
            _ => break,
        };
        power[band] += energy(x[k]) + energy(x[WINDOW - k]);
    }
    // Mean across both channels, compensating for window power (3/8).
    let scale = 2. * (3. / 8.) * (WINDOW * WINDOW) as f32;
    power
        .map(|p| ((p / scale).max(1e-12).log10() * 100.).round() / 10.)
        .to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tones_light_up_their_own_band_in_either_stereo_phase() {
        for (i, hz) in [80., 320., 1000., 3000., 9000.].into_iter().enumerate() {
            let tone = std::array::from_fn(|n| {
                let v = (16384. * (TAU * hz * n as f32 / RATE as f32).sin()) as i16;
                [v, v]
            });
            let same = bands(&tone);
            let opposite = bands(&tone.map(|[l, r]| [l, -r]));
            let left = bands(&tone.map(|[l, _]| [l, 0]));
            for levels in [&same, &opposite] {
                assert!((levels[i] + 9.).abs() < 0.3, "{hz}: {levels:?}");
                assert!(
                    levels.iter().enumerate().all(|(j, v)| i == j || *v < -34.),
                    "{hz}: {levels:?}"
                );
            }
            assert!((left[i] + 12.).abs() < 0.3);
        }
        assert_eq!(bands(&[[32767, -1000]; WINDOW]), [-120.; 5]);
    }
}
