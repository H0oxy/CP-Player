use super::*;
use serde_json::json;
use std::f64::consts::TAU;

// Synthetic 4/4 recordings, with a bright sustained note and a short kick
// at each beat. Put the change in density one or two bars from the edge.
fn music(bpm: usize, tail: bool, before: f64, after: f64) -> Vec<u8> {
    verse(bpm, tail, before, after, 4.)
}

fn verse(bpm: usize, tail: bool, before: f64, after: f64, beats: f64) -> Vec<u8> {
    let beat = 60. * RATE as f64 / bpm as f64;
    let length = 13 * RATE;
    let change = if tail {
        length as f64 - beats * beat
    } else {
        beats * beat + 0.06 * RATE as f64
    };
    let mut pcm = Vec::with_capacity(length * FRAME);
    for i in 0..length {
        let t = i as f64 / RATE as f64;
        let dt = i as f64 - change;
        let level = if dt < 0. { before } else { after };
        let phase = dt.rem_euclid(beat) / RATE as f64;
        let kick = (TAU * 82. * phase).sin() * (-32. * phase).exp();
        let note = (TAU * if tail { 880. } else { 660. } * t).sin();
        let value = ((note * 2800. + kick * 14000.) * level) as i16;
        pcm.extend(value.to_le_bytes());
        pcm.extend((-value).to_le_bytes());
    }
    pcm
}

#[test]
fn four_bars_fit_a_slow_build_without_overriding_the_selected_limit() {
    let old = verse(90, true, 1., 0.4, 8.);
    let new = verse(84, false, 0.9, 1., 8.);
    let plan = Plan::new(&old, &new, 12 * RATE).unwrap();
    assert_eq!(plan.info["style"], "build", "{}", show(&plan));
    assert!(
        (plan.frames as f64 / RATE as f64 - (16. * 60. / 84. + 0.06)).abs() < 0.05,
        "{}",
        show(&plan)
    );
    let attack =
        plan.info["pivot"].as_f64().unwrap() + plan.info["bass_width"].as_f64().unwrap() / 2.;
    assert!((attack * plan.frames as f64 / RATE as f64 - (8. * 60. / 84. + 0.06)).abs() < 0.025);
    let short = Plan::new(&old, &new, 5 * RATE).unwrap();
    assert!(short.frames <= 5 * RATE && short.source_frames() <= 5 * RATE);
}

fn show(plan: &Plan) -> String {
    format!(
        "{} -> {}, style {:?}, {} s, pivot {:?}, rate {:?}",
        plan.info["bpm_out"],
        plan.info["bpm_in"],
        plan.info["style"],
        plan.frames as f64 / RATE as f64,
        plan.info["pivot"],
        plan.info["tempo_ratio"]
    )
}

#[test]
fn slower_entrance_stays_on_grid_across_the_build_and_bass_swap() {
    let old = music(90, true, 1., 0.42);
    let new = music(84, false, 0.85, 1.);
    for max in [5, 10] {
        let plan = Plan::new(&old, &new, max * RATE).unwrap();
        assert_eq!(plan.info["matched"], true, "{}", show(&plan));
        assert_eq!(plan.info["style"], "build", "{}", show(&plan));
        assert!((plan.info["tempo_ratio"].as_f64().unwrap() - 84. / 90.).abs() < 0.004);
        assert!(plan.frames <= max * RATE && plan.source_frames() <= max * RATE);
        let curve = plan.info["envelope"].as_array().unwrap();
        assert_eq!(curve.len(), 101);
        assert_eq!(curve[0], json!([1., 0., 1., 0., 0., 0.]));
        assert!(curve[25][1].as_f64().unwrap() < 0.8);
        assert!(curve[75][4].as_f64().unwrap() > 0.1);
        assert!(curve.iter().all(|row| row[5] == 0.));
        assert!(
            curve
                .iter()
                .all(|row| row[2].as_f64().unwrap() + row[3].as_f64().unwrap() <= 1.00001)
        );

        // Measure the actual attacks in the re-timed samples, independent
        // of the estimated metadata and with opposite stereo phases.
        let mut tail = plan.retimed.unwrap().1;
        let pcm = tail.make_contiguous().as_chunks::<FRAME>().0;
        for i in 1..6 {
            let at = ((0.06 + i as f64 * 60. / 84.) * RATE as f64).round() as usize;
            if at + RATE / 20 > pcm.len() {
                break;
            }
            let peak = |offset: usize| {
                pcm[offset..offset + RATE / 50]
                    .iter()
                    .map(|f| i16::from_le_bytes([f[0], f[1]]).unsigned_abs())
                    .max()
                    .unwrap()
            };
            assert!(peak(at - RATE / 100) > 5000, "missing beat {i} at {at}");
            assert!(peak(at - RATE / 10) < 4000, "double beat {i}");
        }
    }
}

#[test]
fn fast_steady_tempo_correction_has_room_for_four_bars() {
    let old = music(175, true, 1., 1.);
    let new = music(168, false, 1., 1.);
    let long = Plan::new(&old, &new, 12 * RATE).unwrap();
    assert!(
        long.retimed.is_some() && long.sweep.is_none(),
        "{}",
        show(&long)
    );
    let beats = long.frames as f64 / RATE as f64 * 168. / 60.;
    assert!((beats - 16.).abs() < 1., "{}", show(&long));
    let short = Plan::new(&old, &new, 4 * RATE).unwrap();
    assert!(short.frames <= 4 * RATE && short.source_frames() <= 4 * RATE);
}

#[test]
fn drifting_half_time_does_not_force_a_late_two_second_handoff() {
    let old = music(150, true, 1., 1.);
    let new = music(78, false, 1., 1.);
    let plan = Plan::new(&old, &new, 12 * RATE).unwrap();
    assert!(plan.frames >= 5 * RATE, "{}", show(&plan));
    assert_eq!(plan.info["matched"], false);
    assert!(plan.retimed.is_none());
    // Ordering must anticipate the competing low end on these grids.
    let cost = |bass| preview::penalty(Some((150, 78)), None, bass);
    assert!(cost(80) > cost(0));
}

#[test]
fn sustained_level_changes_are_spread_across_the_rendered_handoff() {
    // Isolate the sources on opposite channels. Alternate polarity to
    // exercise the upper band and hold it steady to test the bass path.
    for alternate in [true, false] {
        let signal = |level: i16, channel: usize| {
            let mut pair = [0; FRAME * 2];
            for (i, frame) in pair.as_chunks_mut::<FRAME>().0.iter_mut().enumerate() {
                let value = if i == 1 && alternate { -level } else { level };
                frame[channel..channel + 2].copy_from_slice(&value.to_le_bytes());
            }
            pair.repeat(5 * RATE)
        };
        for (from, to) in [(1200, 12000), (12000, 1200)] {
            let old = signal(from, 0);
            let new = signal(to, 2);
            let mut plan = Plan::new(&old, &new, 5 * RATE).unwrap();
            assert_eq!(plan.frames, 5 * RATE);
            let mut previous = Buffers::default();
            previous
                .pcm
                .extend(&old[old.len() - plan.target() * FRAME..]);
            let next = Playback::new();
            next.volume(1., 1.);
            let mut buf = next.buffers.lock();
            plan.transfer(&mut previous, &mut buf, new.into()).unwrap();

            let mut power = vec![f64::from(from).powi(2); 5];
            let mut block = [0i16; 2 * RATE / 10];
            for _ in 0..50 {
                assert_eq!(buf.render(&mut block), RATE / 10);
                power.push(
                    block.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / (RATE / 10) as f64,
                );
            }
            power.extend([f64::from(to).powi(2); 5]);
            // Compare consecutive half-second RMS windows every 100 ms.
            let jump = power
                .windows(10)
                .map(|w| {
                    (10. * (w[..5].iter().sum::<f64>() / w[5..].iter().sum::<f64>()).log10()).abs()
                })
                .fold(0., f64::max);
            assert!(
                jump < 4.0,
                "{from} -> {to}, alternate {alternate}: {jump:.2} dB"
            );
        }
    }
}

#[test]
fn quiet_release_and_strong_intro_exchange_bass_over_about_two_bars() {
    let old = music(175, true, 0.5, 0.09);
    let new = music(174, false, 0.9, 1.);
    let plan = Plan::new(&old, &new, 10 * RATE).unwrap();
    assert_eq!(plan.info["style"], "highpass", "{}", show(&plan));
    assert_eq!(plan.info["bpm_in"], 174);
    assert!(plan.retimed.is_none());
    assert!(
        (plan.frames as f64 / RATE as f64 - 8. * 60. / 174.).abs() < 0.22,
        "{}",
        show(&plan)
    );
    let curve = plan.info["envelope"].as_array().unwrap();
    assert!(curve[25][5].as_f64().unwrap() > 0.1);
    assert!(curve[75][4].as_f64().unwrap() > 0.1);
    assert!(curve[25][1].as_f64().unwrap() > 0.8);
    // The volume ramp must last longer than the bass swap.
    assert!(curve[10][1].as_f64().unwrap() < 0.5);
    assert!(curve[90][0].as_f64().unwrap() < 0.5);
    assert!(curve[60][3].as_f64().unwrap() > 0.96);
}

#[test]
fn very_loud_entrance_keeps_rising_after_the_bass_exchange() {
    let old = music(150, true, 0.27, 0.06);
    let new = music(150, false, 1., 1.);
    let plan = Plan::new(&old, &new, 10 * RATE).unwrap();
    assert_eq!(plan.info["style"], "highpass", "{}", show(&plan));
    let n = plan.curve.len() - 1;
    assert!(plan.curve[n / 4][1] < 0.6);
    assert!(plan.curve[n / 2][1] < 0.85);
    assert!(plan.curve[3 * n / 4][1] > 0.85);
    assert_eq!(plan.curve[n][1], 1.);
}

#[test]
fn long_beatless_fades_meet_while_both_tracks_are_still_audible() {
    // Independent tones on opposite channels allow measuring both
    // contributions after the actual callback, including bass transfer.
    let ramp = |seconds: usize, fade: usize, tail: bool| {
        let hz = if tail { 440. } else { 700. };
        let mut bytes = vec![0; seconds * RATE * FRAME];
        let channel = if tail { 0 } else { 2 };
        for (i, frame) in bytes.as_chunks_mut::<FRAME>().0.iter_mut().enumerate() {
            let distance = if tail { seconds * RATE - i } else { i };
            let level = (distance as f64 / (fade * RATE) as f64).clamp(0.06, 1.);
            let sample = (12000. * level * (TAU * hz * i as f64 / RATE as f64).sin()) as i16;
            frame[channel..channel + 2].copy_from_slice(&sample.to_le_bytes());
        }
        bytes
    };
    let old = ramp(29, 18, true);
    let new = ramp(21, 8, false);
    let mut plan = Plan::new(&old, &new, 12 * RATE).unwrap();
    assert!(
        plan.target() >= 15 * RATE,
        "late entry at {} frames",
        plan.target()
    );
    assert!((RATE..5 * RATE).contains(&plan.leading));
    assert_eq!(plan.info["matched"], false);
    assert!(plan.retimed.is_none());
    let mut previous = Buffers::default();
    previous
        .pcm
        .extend(&old[old.len() - plan.target() * FRAME..]);
    let next = Playback::new();
    next.volume(1., 1.);
    let mut buf = next.buffers.lock();
    plan.transfer(&mut previous, &mut buf, new.into()).unwrap();
    let mut block = [0i16; 2 * RATE / 100];
    let mut both = 0;
    for _ in 0..plan.frames / (RATE / 100) {
        assert_eq!(buf.render(&mut block), RATE / 100);
        let mut power = [0.; 2];
        for pair in block.as_chunks::<2>().0 {
            for ch in 0..2 {
                power[ch] += (pair[ch] as f64 / 12000.).powi(2) * 2. / (RATE / 100) as f64;
            }
        }
        assert!(power[0] + power[1] > 0.5, "level dipped by more than 3 dB");
        both += usize::from(power[0].min(power[1]) > 0.25_f64.powi(2));
    }
    assert!(both >= 370, "only {both} overlapping 10 ms blocks");
    let held = 8000i16.to_le_bytes().repeat(2 * RATE);
    let recovered = [held.repeat(9), vec![0; 3 * RATE * FRAME], held.repeat(3)].concat();
    let restored = Plan::new(&recovered, &held.repeat(14), 12 * RATE).unwrap();
    assert_eq!((restored.trailing, restored.leading), (0, 0));
    let stable = Plan::new(&held.repeat(14), &held.repeat(14), 12 * RATE).unwrap();
    assert_ne!(plan.frames, stable.frames);
    // Both sides change in the first pair. Verify the two isolated
    // strategies separately so a rising intro can legitimately dominate.
    let release = Plan::new(&old, &held.repeat(14), 12 * RATE).unwrap();
    assert_eq!(release.info["style"], "release");
    assert_eq!(stable.info["style"], "smooth");
    let swell = Plan::new(&held.repeat(14), &ramp(21, 8, false), 12 * RATE).unwrap();
    assert_eq!(swell.info["style"], "swell");
    assert!(swell.frames > stable.frames);
}

#[test]
fn soft_entrance_opens_through_lowpass() {
    let old = music(114, true, 1., 0.65);
    let new = music(114, false, 0.25, 1.);
    let auto = Plan::new(&old, &new, 6 * RATE).unwrap();
    assert_eq!(auto.info["style"], "lowpass", "{}", show(&auto));
    // Neither part should finish its volume change halfway through
    // the filter sweep. Both sides still have room to move.
    let rows = auto.info["envelope"].as_array().unwrap();
    assert!(rows[25][1].as_f64().unwrap() < 0.65);
    assert!(rows[75][0].as_f64().unwrap() < 0.65);
}

#[test]
fn out_of_range_transitions_do_not_stretch_or_filter() {
    let new = music(84, false, 1., 1.);
    let old = music(117, true, 1., 0.4);
    let plan = Plan::new(&old, &new, 5 * RATE).unwrap();
    assert!(plan.retimed.is_none() && plan.sweep.is_none());
    assert_eq!(plan.info["matched"], false);
}

#[test]
fn unmetered_tail_can_make_room_for_a_beat_without_claiming_sync() {
    let held = |sample: i16, frames| sample.to_le_bytes().repeat(frames * 2);
    let len = RATE * 8;
    let end = RATE * 240 / 174;
    let old = [held(1700, len - end), held(320, end)].concat();
    let new = music(174, false, 1., 1.);
    let plan = Plan::new(&old, &new, 5 * RATE).unwrap();
    assert_eq!(plan.info["style"], "highpass", "{}", show(&plan));
    assert_eq!(plan.info["matched"], false);
    assert!(plan.info["bpm_out"].is_null());
    assert!(plan.retimed.is_none());
    let steady = Plan::new(&held(1700, len), &new, 5 * RATE).unwrap();
    assert!(steady.sweep.is_none());
}

#[test]
fn stretched_handoff_uses_the_device_clock_and_discards_a_stale_splice() {
    for (from, to, late) in [(90, 84, 573), (84, 90, 1100), (90, 84, RATE / 20)] {
        let tail = music(from, true, 1., 0.42);
        let head = music(to, false, 0.85, 1.);
        let mut plan = Plan::new(&tail, &head, 5 * RATE).unwrap();
        assert!(plan.retimed.is_some(), "{}", show(&plan));
        let start = tail.len() / FRAME - plan.target() + late;
        let mut old = Buffers::default();
        old.pcm.extend(&tail[start * FRAME..]);
        let next = Playback::new();
        next.volume(1., 1.);
        let (_, seconds) = plan
            .transfer(&mut old, &mut next.buffers.lock(), head.clone().into())
            .unwrap();
        let overlap = (seconds * RATE as f64).round() as usize;
        if late > RATE / 25 {
            assert_eq!(plan.info["matched"], false);
            assert!(plan.info["style"].is_null() && plan.info["tempo_ratio"].is_null());
            assert_eq!(plan.leading, 0);
        } else {
            assert_eq!(plan.leading, late);
            assert_eq!(overlap, plan.frames - late);
        }
        let split = overlap / 2;
        let mut samples = vec![0; (overlap + 32) * 2];
        assert_eq!(next.buffers.lock().render(&mut samples[..split * 2]), split);
        let (elapsed, fade) = next.park();
        let resume = ((plan.offset() + elapsed) * RATE as f64).round() as usize;
        assert_eq!(resume, plan.leading + split);
        let resumed = next.successor();
        resumed.volume(1., 1.);
        resumed.resume_fade(fade);
        let mut b = resumed.buffers.lock();
        b.pcm.extend(&head[resume * FRAME..]);
        assert_eq!(b.render(&mut samples[split * 2..]), overlap + 32 - split);
        let at = |pcm: &[u8], frame: usize| {
            i16::from_le_bytes([pcm[frame * FRAME], pcm[frame * FRAME + 1]])
        };
        assert_eq!(samples[0], at(&tail, start));
        assert!(samples.as_chunks::<2>().0.iter().all(|f| f[0] == -f[1]));
        for i in overlap - 1..overlap + 32 {
            assert_eq!(samples[i * 2], at(&head, i + plan.leading));
        }
    }
}
