use super::*;
use crate::audio::{Buffers, FRAME, crossfade::Plan};

// Numerical fixtures only. Use alternating wide and centred test
// signals to vary periodicity separately from level and stereo width.
#[derive(Clone, Copy, Debug)]
enum Pattern {
    Wide,
    Steady,
    Noise,
    Variable,
}

fn blocks(kind: Pattern, count: usize, level: i16) -> Vec<u8> {
    let mut pcm = Vec::with_capacity(count * HOP * FRAME);
    let mut state = 27u32;
    for i in 0..count * HOP {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = (((state as i32) as f32 / i32::MAX as f32) * f32::from(level)) as i16;
        let periodic = if i % 200 < 100 { level } else { -level };
        let mid = match kind {
            Pattern::Wide => 0,
            Pattern::Noise => noise,
            Pattern::Variable if (i / (4 * HOP)) % 5 == 3 => noise,
            _ => periodic,
        };
        let side = if matches!(kind, Pattern::Wide) {
            periodic
        } else {
            0
        };
        pcm.extend((mid + side).to_le_bytes());
        pcm.extend((mid - side).to_le_bytes());
    }
    pcm
}

#[test]
fn intermittent_noise_hits_and_unbroken_tones_are_not_a_voice() {
    let find = |bytes: &[u8]| entrance(&Edge::new(bytes, true, 5 * RATE).unwrap(), 500);
    let wide = blocks(Pattern::Wide, 240, 2400);
    for event in [Pattern::Steady, Pattern::Noise, Pattern::Wide] {
        let input = [&wide[..], &blocks(event, 150, 4700)].concat();
        assert_eq!(find(&input), None, "{event:?}");
    }
    let hit = [&wide[..], &blocks(Pattern::Variable, 10, 4700), &wide].concat();
    assert_eq!(find(&hit), None);
    let short = [&wide[..], &blocks(Pattern::Variable, 45, 4700)].concat();
    assert_eq!(find(&short), None);
}

#[test]
fn early_lead_keeps_a_quiet_release_through_the_attack_even_after_a_late_transfer() {
    let tail = blocks(Pattern::Wide, 800, 4900);
    for at in [218, 371] {
        let head = [
            blocks(Pattern::Wide, at, 2200),
            blocks(Pattern::Variable, 270, 5000),
        ]
        .concat();
        for late in [0, RATE / 100] {
            let mut plan = Plan::prepare(
                &tail,
                &head,
                5 * RATE,
                100 * RATE,
                true,
                Default::default(),
                (None, None),
            )
            .unwrap();
            assert_eq!(plan.info["style"], "lead");
            let tail_frames = plan.frames - at * HOP;
            assert!((35 * HOP..=95 * HOP).contains(&tail_frames));
            let [a, b, x, y] = plan.curve[at];
            assert!((0.05..=0.21).contains(&a));
            assert_eq!([b, x, y], [1., a, 0.]);
            assert_eq!((plan.leading, plan.trailing, plan.recovery), (0, 0, 0));
            assert_eq!(plan.curve.last().unwrap(), &[0., 1., 0., 0.]);
            assert!(plan.curve.windows(2).all(|p| p[0][0] >= p[1][0]));
            let mut old = Buffers {
                pcm: tail[tail.len() - (plan.target() - late) * FRAME..]
                    .to_vec()
                    .into(),
                ..Default::default()
            };
            let mut next = Buffers {
                volume: [1., 1.],
                ..Default::default()
            };
            plan.transfer(&mut old, &mut next, head.clone().into())
                .unwrap();
            assert_eq!(plan.leading, late);
            let actual = plan.frames - late;
            let mut result = vec![0; 2 * (actual + RATE)];
            for block in result.chunks_mut(706) {
                assert_eq!(next.render(block), block.len() / 2);
            }
            let dry = &head[plan.frames * FRAME..][..RATE * FRAME];
            assert!(
                result[actual * 2..]
                    .iter()
                    .flat_map(|x| x.to_le_bytes())
                    .eq(dry.iter().copied())
            );
        }
        let ordinary = Plan::prepare(
            &tail,
            &head,
            4 * RATE,
            100 * RATE,
            false,
            Default::default(),
            (None, None),
        )
        .unwrap();
        assert_eq!(ordinary.info["style"], "plain");
        assert_eq!(ordinary.frames, 4 * RATE);
    }
}

#[test]
fn live_leveling_does_not_boost_a_quiet_backing_into_the_first_word() {
    use crate::audio::LiveGain;

    let tail = blocks(Pattern::Wide, 800, 4900);
    let head = [
        blocks(Pattern::Wide, 300, 1800),
        blocks(Pattern::Variable, 320, 5500),
    ]
    .concat();
    let mut plan = Plan::prepare(
        &tail,
        &head,
        5 * RATE,
        100 * RATE,
        true,
        Default::default(),
        (None, Some(Default::default())),
    )
    .unwrap();
    assert_eq!(plan.info["style"], "lead");
    let mut old = Buffers {
        pcm: tail[tail.len() - plan.target() * FRAME..].to_vec().into(),
        ..Default::default()
    };
    let mut next = Buffers {
        live_gain: Some(LiveGain::default()),
        volume: [1., 1.],
        ..Default::default()
    };
    plan.transfer(&mut old, &mut next, head.into()).unwrap();
    let mut result = vec![0; 2 * RATE * 4];
    for block in result.chunks_mut(882) {
        assert_eq!(next.render(block), block.len() / 2);
    }
    // The remaining old sound is entirely in the side channel.
    // At the entrance the dry centre must not inherit the intro's boost.
    for pair in result[6 * RATE..][..RATE / 5].as_chunks::<2>().0 {
        let centre = (i32::from(pair[0]) + i32::from(pair[1])) / 2;
        assert!((centre.abs() - 5500).abs() <= 1, "{centre}");
    }
}

#[test]
fn the_release_follows_the_playing_level_instead_of_the_encoded_peak() {
    use crate::audio::normalize::Level;
    let tail = blocks(Pattern::Wide, 800, 18000);
    let head = [
        blocks(Pattern::Wide, 300, 1900),
        blocks(Pattern::Variable, 320, 5400),
    ]
    .concat();
    let mut level = Level::default();
    for &[a, b, c, d] in tail.as_chunks::<FRAME>().0 {
        level.apply([i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])]);
    }
    let plan = |gain| {
        let plan = Plan::prepare(
            &tail,
            &head,
            5 * RATE,
            100 * RATE,
            true,
            Default::default(),
            (gain, None),
        )
        .unwrap();
        assert_eq!(plan.info["style"], "lead");
        assert_eq!(plan.info["vocal_after"], 3.);
        plan
    };
    let raw = plan(None);
    let leveled = plan(Some(level));
    assert!(leveled.frames > raw.frames + 5 * HOP);
    assert!(leveled.curve[300][0] > raw.curve[300][0]);
    assert_eq!((leveled.leading, leveled.trailing), (0, 0));
}

#[test]
fn a_repeated_opening_handles_two_hops_of_padding_but_rejects_a_flat_bed() {
    let mut levels = vec![900.; 500];
    assert!(!repeated(&levels));
    for i in [4, 17, 91, 123, 187, 256, 269, 343, 375, 439] {
        levels[i] = 2200.;
    }
    assert!(repeated(&levels));
    levels[250..].fill(900.);
    assert!(!repeated(&levels));
}

#[test]
fn interior_cue_requires_repetition_in_both_recordings() {
    let mut tail = blocks(Pattern::Wide, 800, 4000);
    let mut head = blocks(Pattern::Wide, 800, 1800);
    for signal in [&mut tail, &mut head] {
        for hop in signal.chunks_mut(HOP * FRAME).skip(5).step_by(50) {
            for word in hop.as_chunks_mut::<2>().0 {
                *word = (i16::from_le_bytes(*word) * 2).to_le_bytes();
            }
        }
    }
    head.extend(blocks(Pattern::Wide, 320, 1300));
    head.extend(blocks(Pattern::Variable, 200, 5000));
    let old = Edge::new(&tail, false, 10 * RATE).unwrap();
    let new = Edge::new(&head, true, 10 * RATE).unwrap();
    let grid = old.rhythm().unwrap();
    let cue = choose(&old, &new, Some(&grid), 5 * RATE, 10 * RATE, None).unwrap();
    assert_eq!(cue.skip, 800);
    assert_eq!(cue.cut + cue.frames / HOP, 800);
    assert_eq!(cue.onset, 320);
    // Keep an extra quiet beat after the protected entrance.
    assert!(cue.frames / HOP >= cue.onset + 120);
    assert!(cue.residual <= 0.21);
    let flat = blocks(Pattern::Wide, 800, 4000);
    let flat = Edge::new(&flat, false, 10 * RATE).unwrap();
    assert!(choose(&flat, &new, Some(&grid), 5 * RATE, 10 * RATE, None).is_none());
    assert!(choose(&old, &new, Some(&grid), 5 * RATE, 6 * RATE, None).is_none());
    assert!(choose(&old, &new, Some(&grid), 5 * RATE, 10 * RATE, Some(0)).is_none());
}
