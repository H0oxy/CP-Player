use super::*;
use crate::audio::{
    Buffers,
    crossfade::effects::{Effect, Processor},
};

fn block(value: i16, n: usize) -> Vec<u8> {
    [value.to_le_bytes(), (-value).to_le_bytes()]
        .concat()
        .repeat(n)
}

#[test]
fn loops_borrow_only_the_previous_repeated_audio_and_leave_the_return_untouched() {
    let beat = 8 * STEP;
    for beats in [1, 2, 4, 8, 16] {
        let span = beats * beat;
        let mut phrase = block(600, span);
        phrase[..span * FRAME / 4].copy_from_slice(&block(3800, span / 4));
        let at = beat * 3;
        let gap = span - STEP;
        let intro = block(1500, at);
        let back = block(2500, beat * 2);
        let bytes = [phrase.clone(), phrase].concat();
        let body = [
            bytes[bytes.len().saturating_sub(at * FRAME)..].to_vec(),
            block(0, gap),
            back,
        ]
        .concat();
        let tail = [bytes.clone(), block(0, gap), block(2500, beat * 2)].concat();
        let at = at.min(2 * span);
        let head = [
            intro[..at * FRAME].to_vec(),
            block(0, gap),
            block(3100, beat * 2),
        ]
        .concat();
        let mut a = Passage::new(&body);
        let b = Passage::new(&head);
        let mut plan = Plan::plain(body.len() / FRAME).unwrap();
        assert!(repeat::fill(&mut plan, &tail, &a, &b).is_none());
        plan.beat_frames = Some(beat);
        a.foreground = 0.9;
        assert!(repeat::fill(&mut plan, &tail, &a, &b).is_none());
        a.foreground = 0.;
        let mut flat = tail.clone();
        flat[..bytes.len()].copy_from_slice(&block(2500, 2 * span));
        assert!(repeat::fill(&mut plan, &flat, &a, &b).is_none());
        repeat::fill(&mut plan, &tail, &a, &b).unwrap();
        assert_eq!(plan.info["loop_beats"], beats);
        assert_eq!(plan.source_frames(), plan.frames);
        let mixed = plan.retimed.as_mut().unwrap().1.make_contiguous();
        assert_eq!(&mixed[..(at + 1) * FRAME], &body[..(at + 1) * FRAME]);
        assert_eq!(
            &mixed[(at + gap - 1) * FRAME..],
            &body[(at + gap - 1) * FRAME..]
        );
        let middle = (at + gap / 2) * FRAME;
        assert_eq!(
            i16::from_le_bytes(mixed[middle..middle + 2].try_into().unwrap()),
            390
        );
    }
}

fn section(amplitudes: &[u16]) -> Passage {
    Passage::from_blocks(
        amplitudes
            .iter()
            .map(|&x| {
                let p = f32::from(x).powi(2);
                let mut e = Energy::default();
                e.mid = 0.65 * p;
                e.low = 0.3 * p;
                e.high = 0.05 * p;
                e
            })
            .collect(),
    )
}

#[test]
fn rhythmic_returns_are_subdivisions_that_land_in_measured_gaps() {
    use Effect::*;
    for (quarter, want) in [
        (2, [DelayHalfCut, EchoHalfCut, EchoHalfFade]),
        (
            3,
            [
                DelayThreeQuarterCut,
                EchoThreeQuarterCut,
                EchoThreeQuarterFade,
            ],
        ),
        (4, [EchoOneCut, EchoOneCut, EchoOneFade]),
    ] {
        for (case, effect) in want.into_iter().enumerate() {
            let mut plan = Plan::plain(6 * RATE).unwrap();
            let mut old = [1200; 120];
            let mut new = [1200; 120];
            old[80..].fill(if case == 0 { 2800 } else { 320 });
            if case != 2 {
                new[80..].fill(3500);
            }
            // Isolated measurement spikes followed by one empty window.
            for i in [8, 25, 42, 59] {
                old[i] = 11000;
                old[i + quarter * 3] = 0;
                new[i + quarter * 3] = 0;
            }
            plan.beat_frames = Some(12 * STEP);
            let mut a = section(&old);
            let b = section(&new);
            ambience::apply(&mut plan, &a, &b);
            assert_eq!(plan.info["effect"], effect.name());
            assert!(plan.processing.effect.is_some());
            a.foreground = 0.95;
            let mut rejected = Plan::plain(6 * RATE).unwrap();
            rejected.beat_frames = plan.beat_frames;
            ambience::apply(&mut rejected, &a, &b);
            assert!(!rejected.processing.active());
        }
    }
}

#[test]
fn rooms_require_a_release_and_a_quiet_place_for_the_return() {
    use Effect::*;
    for (gap, cut, expect) in [
        (40, false, ReverbMid),
        (70, true, ReverbCut),
        (70, false, ReverbFade),
    ] {
        let mut plan = Plan::plain(6 * RATE).unwrap();
        let mut old = [2200; 120];
        let mut new = [2200; 120];
        old[80..].fill(400);
        if cut {
            new[80..].fill(5600);
        }
        ambience::apply(&mut plan, &section(&old), &section(&new));
        assert!(!plan.processing.active());
        old[gap - 6..gap + 6].fill(100);
        new[gap - 6..gap + 6].fill(100);
        ambience::apply(&mut plan, &section(&old), &section(&new));
        assert_eq!(plan.info["effect"], expect.name());
    }
}

#[test]
fn the_callback_takes_only_outgoing_audio_into_the_effect_and_resets_it_on_stall() {
    let length = 2 * RATE;
    let mut plan = Plan::plain(length).unwrap();
    let mut input = vec![0; length * FRAME];
    let strike = RATE / 2;
    let width = RATE / 4;
    input[strike * FRAME..][..2].copy_from_slice(&10000i16.to_le_bytes());
    let mut new = Buffers {
        volume: [1.; 2],
        ..Default::default()
    };
    let mut old = Buffers::default();
    let late = RATE / 100;
    old.pcm.extend(&input[late * FRAME..]);
    let mut next = vec![0; length * FRAME];
    next[strike * FRAME + 2..][..2].copy_from_slice(&12000i16.to_le_bytes());
    let effect = Effect::DelayHalfCut;
    let setup = |p: &mut Plan| {
        p.processing.effect = Some(Box::new(Processor::new(effect, length, width * 2).unwrap()));
        p.info["effect"] = effect.name().into();
    };
    setup(&mut plan);
    plan.transfer(&mut old, &mut new, next.clone().into())
        .unwrap();
    let mut pcm = vec![0; 2 * (length - late)];
    for part in pcm.chunks_mut(1022) {
        assert_eq!(new.render(part), part.len() / 2);
    }
    assert!(pcm[2 * (strike - late) + 1] > 0);
    assert!(pcm[2 * (strike + width - late)] > 0);
    assert_eq!(pcm[2 * (strike + width - late) + 1], 0);
    assert_eq!(pcm[pcm.len() - 2..], [0, 0]);

    let mut old = Buffers::default();
    old.pcm.extend(&input[RATE / 5 * FRAME..]);
    let mut new = Buffers::default();
    let mut plan = Plan::plain(length).unwrap();
    setup(&mut plan);
    for key in [
        "volume_mode",
        "eq_mode",
        "filter_mode",
        "loop_beats",
        "contour_db",
    ] {
        plan.info[key] = 1.into();
    }
    plan.transfer(&mut old, &mut new, next.into()).unwrap();
    assert!(!new.fade.unwrap().processing.active());
    for key in [
        "effect",
        "volume_mode",
        "eq_mode",
        "filter_mode",
        "loop_beats",
        "contour_db",
    ] {
        assert!(plan.info.get(key).is_none());
    }
}
