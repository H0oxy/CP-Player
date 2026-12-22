use super::{FRAME, Plan, RATE};
use std::f64::consts::TAU;

// Each note lasts until the next attack. A shared kick sits under a wide
// melody and a fixed noise floor, with different accents across the bar.
fn passage(intervals_ms: &[usize], gain: f64) -> Vec<u8> {
    let mut pcm = Vec::with_capacity(intervals_ms.iter().sum::<usize>() * RATE * FRAME / 1000);
    let mut seed = 41_u32;
    for (beat, &ms) in intervals_ms.iter().enumerate() {
        let hz = [330., 392., 494., 440.][beat % 4];
        let accent = [1., 0.62, 0.83, 0.71][beat % 4];
        for i in 0..ms * RATE / 1000 {
            let t = i as f64 / RATE as f64;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = seed as i32 as f64 / i32::MAX as f64;
            let kick = accent * 14000. * (TAU * 78. * t).sin() * (-36. * t).exp();
            let melody = 3700. * (TAU * hz * t).sin();
            for note in [melody, -melody] {
                let sample = (gain * (kick + note) + 180. * noise) as i16;
                pcm.extend(sample.to_le_bytes());
            }
        }
    }
    pcm
}

#[test]
fn quiet_but_active_bars_are_not_dead_air_at_unrelated_tempos() {
    let fast = [410; 16];
    let slow = [600; 16];
    let mut old = passage(&fast, 1.);
    let tail = passage(&fast, 0.25);
    old.extend_from_slice(&tail);
    let mut new = passage(&slow, 0.25);
    let intro = new.len();
    new.extend(passage(&slow, 1.));

    let plan = Plan::new(&old, &new, 12 * RATE).unwrap();
    // At least two of the four quieter bars on each side must survive.
    assert!(
        plan.trailing * FRAME <= tail.len() / 2,
        "outro: {}",
        plan.trailing
    );
    assert!(plan.leading * FRAME <= intro / 2, "intro: {}", plan.leading);
    assert_eq!(plan.info["matched"], false);
    assert_eq!(plan.source_frames(), plan.frames);
}

#[test]
fn irregular_attacks_do_not_lock_to_a_regular_pulse_in_either_direction() {
    let free = passage(
        &[
            406, 744, 570, 335, 691, 901, 287, 453, 811, 627, 478, 258, 571, 727, 365, 635,
        ],
        0.8,
    );
    let regular = passage(&[500; 16], 1.);
    for (old, new) in [(&free, &regular), (&regular, &free)] {
        let plan = Plan::new(old, new, 6 * RATE).unwrap();
        assert_eq!(plan.info["matched"], false);
        assert_eq!(plan.source_frames(), plan.frames);
    }
}

#[test]
fn matched_cues_fit_a_partial_buffer_after_skipping_silence() {
    let old = passage(&[500; 24], 0.7);
    let mut new = vec![0; RATE * FRAME];
    new.extend(passage(&[490; 11], 1.));
    let plan = Plan::new(&old, &new, 12 * RATE).unwrap();
    assert_eq!(plan.info["matched"], true);
    assert!(plan.leading >= RATE * 9 / 10);
    assert!(plan.target() * FRAME <= old.len());
    assert!((plan.leading + plan.frames) * FRAME <= new.len());
}

#[test]
fn interior_changes_meet_on_the_beat_and_use_the_correct_source_audio() {
    // Both edges are musical throughout. One part softens sixteen beats
    // before the end, the other grows after seven beats.
    for (period, next) in [(500, 520), (400, 390)] {
        let mut old = passage(&[period; 28], 1.);
        let drop = old.len() / FRAME;
        old.extend(passage(&[period; 16], 0.65));
        let mut new = passage(&[next; 7], 0.72);
        let rise = new.len() / FRAME;
        new.extend(passage(&[next; 27], 1.));
        let mut plan = Plan::new(&old, &new, 12 * RATE).unwrap();
        let start = old.len() / FRAME - plan.target();
        assert!(
            plan.trailing > RATE && plan.leading > RATE / 2,
            "exit {}, entry {}",
            plan.trailing,
            plan.leading
        );
        assert_eq!(plan.info["matched"], true);
        assert!((start + plan.source_frames() / 2).abs_diff(drop) < RATE / 25);
        assert!((plan.leading + plan.frames / 2).abs_diff(rise) < RATE / 25);
        assert_eq!(plan.offset(), plan.leading as f64 / RATE as f64);
        let intro = &plan.retimed.as_mut().unwrap().1.make_contiguous()[..RATE / 50 * FRAME];
        assert_eq!(intro, &old[start * FRAME..start * FRAME + intro.len()]);
    }
}
