use super::{Effect::*, Processor, RATE, ROOM};

#[test]
fn timing_must_fit_complete_replies() {
    let beat = RATE / 2;
    for unknown in [0, usize::MAX] {
        assert!(Processor::new(EchoHalfFade, RATE, unknown).is_none());
        assert!(Processor::new(DelayThreeQuarterCut, RATE, unknown).is_none());
        assert!(Processor::new(ReverbFade, RATE, unknown).is_some());
    }
    assert!(Processor::new(ReverbFade, 128, beat).is_none());
    assert!(Processor::new(DelayHalfCut, beat, beat).is_none());
    assert!(Processor::new(DelayHalfCut, beat + RATE / 10, beat).is_some());
    assert!(Processor::new(EchoOneFade, 3 * beat, beat).is_none());
    assert!(Processor::new(EchoOneFade, 3 * beat + RATE / 10, beat).is_some());
}

#[test]
fn replies_keep_their_grid_polarity_and_channel_ratio() {
    let beat = RATE / 4 + 1;
    for (effect, interval, echo) in [
        (DelayHalfCut, 5513, false),
        (DelayThreeQuarterCut, 8270, false),
        (EchoHalfCut, 5513, true),
        (EchoHalfFade, 5513, true),
        (EchoThreeQuarterCut, 8270, true),
        (EchoThreeQuarterFade, 8270, true),
        (EchoOneCut, 11026, true),
        (EchoOneFade, 11026, true),
    ] {
        let mut fx = Processor::new(effect, RATE * 2, beat).unwrap();
        let pulse = RATE / 3;
        let mut first = 0.;
        let mut second = 0.;
        for i in 0..=pulse + interval * 2 {
            let input = if i == pulse { [1., -0.5] } else { [0.; 2] };
            let [l, r] = fx.apply(input, i);
            assert_eq!(l, -2. * r);
            if i == pulse + interval {
                first = l;
            } else if i == pulse + interval * 2 {
                second = l;
            } else if i != pulse {
                assert_eq!(l, 0., "early return from {}", fx.effect.name());
            }
        }
        assert!(first > 0.1);
        if echo {
            assert!(second > 0. && second < first * 0.33);
        } else {
            assert_eq!(second, 0.);
        }
    }
}

#[test]
fn room_reflects_into_multiple_paths_without_crossing_channels() {
    let mut fx = Processor::new(ReverbFade, RATE, 0).unwrap();
    let pulse = RATE / 4;
    let mut energy = 0.;
    for i in 0..=pulse + 4 * ROOM[3] {
        let [l, r] = fx.apply([if i == pulse { 1. } else { 0. }, 0.], i);
        assert_eq!(r, 0.);
        if i < pulse + ROOM[0] && i != pulse {
            assert_eq!(l, 0.);
        } else if ROOM.contains(&i.saturating_sub(pulse)) {
            assert!(l > 0.01);
        } else if i > pulse + ROOM[3] + 100 {
            energy += l * l;
        }
    }
    assert!(energy > 1e-6);
}

#[test]
fn envelopes_open_only_after_warmup_and_drop_the_tail() {
    for effect in [ReverbMid, ReverbFade, ReverbCut, DelayHalfCut, EchoHalfFade] {
        let mut fx = Processor::new(effect, RATE, RATE / 4).unwrap();
        assert_eq!(fx.amount(RATE / 10), 0.);
        assert!(fx.amount(RATE / 4) > 0.1);
        let late = fx.amount(RATE * 9 / 10);
        match effect {
            ReverbMid => assert_eq!(fx.amount(RATE / 2) + late, 0.),
            ReverbFade | EchoHalfFade => assert!(late > 0. && late < 0.05),
            _ => assert!(late > 0.1),
        }
        for i in 0..RATE {
            let input = [1., if i % 2 == 0 { -1. } else { 1. }];
            let out = fx.apply(input, i);
            assert!(out.iter().all(|v| v.abs() <= 1.000001));
            if i == 0 {
                assert_eq!(out, input);
            } else if i == RATE - 2 {
                assert!(out[0] < 0.00002);
            } else if i == RATE - 1 {
                assert_eq!(out, [0.; 2]);
            }
        }
        assert_eq!(fx.apply([1., -1.], RATE), [0.; 2]);
    }
}
