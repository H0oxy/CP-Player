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
    for gain in [0.12, 0.15, 0.17, 0.20, 0.25] {
        let mut old = passage(&[410; 32], 1.);
        old.extend(passage(&[410; 16], gain));
        let mut new = passage(&[600; 16], gain);
        new.extend(passage(&[600; 18], 1.));
        let plan = Plan::new(&old, &new, 12 * RATE).unwrap();
        assert_eq!((plan.leading, plan.trailing), (0, 0), "gain {gain}");
        assert_eq!(plan.info["matched"], false);
        assert_eq!(plan.source_frames(), plan.frames);
    }
}

#[test]
fn short_rhythmic_intro_keeps_the_first_downbeat() {
    let old = passage(&[410; 32], 1.);
    let mut new = passage(&[600; 8], 0.12);
    new.extend(passage(&[600; 18], 1.));
    let plan = Plan::new(&old, &new, 12 * RATE).unwrap();
    assert_eq!(plan.leading, 0);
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

// A steady instrumental backing loses its kick long before the file
// ends. Soft clicks continue on the grid, but cannot carry a handoff.
fn drum_ending(period: usize, soft: usize) -> Vec<u8> {
    let mut pcm = passage(&[period; 24], 1.);
    let mut coda = passage(&vec![period; soft], 0.065);
    for (i, frame) in coda.as_chunks_mut::<FRAME>().0.iter_mut().enumerate() {
        let note = (1350. * (TAU * 410. * i as f64 / RATE as f64).sin()) as i16;
        for (c, data) in frame.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *data = (i16::from_le_bytes(*data) + if c == 0 { note } else { -note }).to_le_bytes();
        }
    }
    pcm.extend(coda);
    pcm
}

#[test]
fn match_kicks_before_the_outro_instead_of_clicks_in_the_coda() {
    for (a, b) in [(510, 500), (480, 500), (500, 500)] {
        let old = drum_ending(a, 22);
        let mut new = vec![0; RATE / 10 * FRAME];
        new.extend(passage(&[b; 36], 1.));
        let dropped = 24 * a * RATE / 1000;
        let mut plan = Plan::prepare(
            &old,
            &new,
            12 * RATE,
            old.len() / FRAME * 3,
            true,
            Default::default(),
            (None, None),
        )
        .unwrap();
        let start = old.len() / FRAME - plan.target();
        assert!(
            start + 15 * a * RATE / 1000 < dropped,
            "join {} after the last useful bar, {:?}",
            start,
            plan.info["style"]
        );
        assert!(start + plan.source_frames() > dropped);
        assert!(plan.leading < RATE / 10);
        assert_eq!(plan.info["matched"], true);
        assert_eq!(plan.info["style"], "drums");
        assert!(plan.sweep.is_some());
        assert_eq!(plan.info["volume_mode"], "drums");
        let swap =
            plan.info["pivot"].as_f64().unwrap() + 0.5 * plan.info["bass_width"].as_f64().unwrap();
        let handoff = start + (swap * plan.source_frames() as f64).round() as usize;
        assert!(handoff.abs_diff(dropped) < RATE / 25);
        let center = (swap * (plan.curve.len() - 1) as f64).ceil() as usize;
        let [old_gain, new_gain, removed, _] = plan.curve[center];
        assert!(old_gain > 0.1 && new_gain > old_gain);
        assert!((old_gain - removed).abs() < 0.001);
        assert!(plan.curve.last().unwrap()[0] < 0.001);
        // Inspect the actual time-stretched samples. Both channels keep
        // the kick while the backing has opposite stereo polarity.
        let stretched = plan
            .retimed
            .as_mut()
            .map(|(_, data)| data.make_contiguous() as &[u8]);
        let raw = stretched.unwrap_or(&old[start * FRAME..]);
        let pulse = |i: usize| {
            raw[i * FRAME..][..FRAME * RATE / 30]
                .as_chunks::<FRAME>()
                .0
                .iter()
                .map(|&[a, b, c, d]| {
                    (i32::from(i16::from_le_bytes([a, b])) + i32::from(i16::from_le_bytes([c, d])))
                        .abs()
                })
                .max()
                .unwrap()
        };
        for beat in 0..16 {
            let at = RATE / 10 - plan.leading + beat * b * RATE / 1000;
            assert!(pulse(at - RATE / 70) > 6000, "beat {beat} missing at {at}");
            assert!(pulse(at + RATE / 5) < 1000);
        }
    }
}

#[test]
fn kick_matching_keeps_a_returning_phrase_and_rejects_unrelated_tempos() {
    let mut old = drum_ending(500, 22);
    let slow = passage(&[650; 28], 1.);
    let plan = Plan::new(&old, &slow, 12 * RATE).unwrap();
    assert_ne!(plan.info["style"], "drums");
    assert_eq!(plan.info["matched"], false);
    // A sustained final chord after a long break has no drum hits.
    // Do not discard it just to bring the two kick patterns together.
    for i in 0..2 * RATE {
        let note = (8000. * (TAU * 540. * i as f64 / RATE as f64).sin()) as i16;
        old.extend(note.to_le_bytes());
        old.extend(note.to_le_bytes());
    }
    let next = passage(&[500; 36], 1.);
    let plan = Plan::new(&old, &next, 12 * RATE).unwrap();
    assert_ne!(plan.info["style"], "drums");
    assert_eq!(plan.trailing, 0);
}

#[test]
fn a_musical_entry_needs_a_repeated_build_and_a_better_mix() {
    use super::analysis::entrance::propose;
    let mut new = passage(&[400; 56], 1.);
    for (i, pair) in new.as_chunks_mut::<FRAME>().0.iter_mut().enumerate() {
        let t = i as f64 / RATE as f64;
        let burst = 5000. * (TAU * 3300. * t).sin() * (-35. * (t % 0.4)).exp();
        let level = (0.2 + t * 0.038).min(1.0);
        for s in pair.as_chunks_mut::<2>().0 {
            *s = (((i16::from_le_bytes(*s) as f64 + burst) * level) as i16).to_le_bytes();
        }
    }
    let entry = propose(&new, 9.6).unwrap();
    assert!(entry.abs_diff(956 * RATE / 100) < RATE / 50);
    assert!(propose(&new, 0.).is_none());
    assert!(propose(&new[..10 * RATE * FRAME], 9.6).is_none());
    let old = passage(&[610; 40], 1.);
    let hints = super::CueHints {
        intro: 9.6,
        incoming_seconds: 60.,
        ..Default::default()
    };
    // Both entrances work equally well here, so preserve the music.
    for smart in [true, false] {
        let plan = Plan::prepare(
            &old,
            &new,
            12 * RATE,
            100 * RATE,
            smart,
            hints,
            (None, None),
        )
        .unwrap();
        assert_eq!(plan.leading, 0);
    }
    let strong = passage(&[400; 2], 1.);
    new[..strong.len()].copy_from_slice(&strong);
    assert!(propose(&new, 9.6).is_none());
}
