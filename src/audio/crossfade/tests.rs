use super::*;

#[test]
fn pause_and_priority_keep_the_current_envelope() {
    for attack in [true, false] {
        let p = Playback::new();
        p.volume(1., 1.);
        p.buffers
            .lock()
            .pcm
            .extend(12000i16.to_le_bytes().repeat(RATE * 20));
        if attack {
            p.soften_start(5000, 10.);
        } else {
            p.soften_end(5000);
        }
        let n = RATE * if attack { 1 } else { 9 };
        let mut before = vec![0; n * 2];
        p.buffers.lock().render(&mut before);
        let last = before[n * 2 - 1];
        assert!(last > 4000 && last < 4300);
        let (elapsed, fade) = p.park();
        let next = p.successor();
        next.volume(1., 1.);
        next.resume_fade(fade);
        assert_eq!(elapsed, n as f64 / RATE as f64);
        next.buffers
            .lock()
            .pcm
            .extend(12000i16.to_le_bytes().repeat((RATE * 10 - n) * 2));
        next.soften_end(5000);
        let mut first = [0; 2];
        next.buffers.lock().render(&mut first);
        assert!(last.abs_diff(first[0]) <= 1, "{last} to {first:?}");
        let mut priority = next.priority_fade(5000, 30., None).unwrap();
        assert!(first[0].abs_diff(priority.block()([0; 2])[0]) <= 1);
    }
}

#[test]
fn priority_during_an_overlap_continues_the_mixed_signal() {
    let p = Playback::new();
    p.volume(1., 1.);
    let mut old = Buffers::default();
    old.pcm.extend(12000i16.to_le_bytes().repeat(RATE * 10));
    Plan::plain(5 * RATE)
        .unwrap()
        .transfer(
            &mut old,
            &mut p.buffers.lock(),
            8000i16.to_le_bytes().repeat(RATE * 20).into(),
        )
        .unwrap();
    let mut first = vec![0; RATE * 2];
    p.buffers.lock().render(&mut first);
    let mut priority = p.priority_fade(5000, 30., None).unwrap();
    let frames = priority.frames;
    let mut mix = priority.block();
    assert!(first.last().unwrap().abs_diff(mix([5000; 2])[0]) <= 1);
    for _ in 1..frames - 1 {
        mix([5000; 2]);
    }
    assert_eq!(mix([5000; 2]), [5000; 2]);
}

#[tokio::test]
async fn plain_transition_keeps_an_unmeasurable_window_without_measuring_tempo() {
    let p = Playback::new();
    p.buffers.lock().frames = (RATE * 10) as u64;
    p.buffers.lock().pcm.extend(vec![0; 5 * RATE * FRAME]);
    let head = vec![0; 5 * RATE * FRAME];
    let plan = p
        .plan_fade(&head, 5., false, None, CueHints::default(), None)
        .await
        .unwrap();
    assert_eq!(plan.frames, 5 * RATE);
    assert_eq!((plan.leading, plan.trailing), (0, 0));
    assert!(plan.info.get("bpm_in").is_none());
    assert_eq!(plan.info["simple"], true);
    // At 5 seconds both sources should already have useful gain 625 ms
    // inside either edge. A slow start used to squander over a second.
    let n = plan.curve.len() - 1;
    assert!(plan.curve[n / 8][1] > 0.25 && plan.curve[7 * n / 8][0] > 0.25);
    assert!(plan.curve[1][1] < 0.02 && plan.curve[n - 1][0] < 0.02);
    for [outgoing, incoming, x, y] in plan.curve {
        assert!((outgoing * outgoing + incoming * incoming - 1.).abs() < 0.00001);
        assert_eq!((x, y), (0., 0.));
    }
}

#[test]
fn standby_decoder_must_be_ready_before_the_release_starts() {
    let p = Playback::new();
    p.buffers
        .lock()
        .pcm
        .extend(12000i16.to_le_bytes().repeat(RATE * 2 * 4));
    p.soften_end(5000);
    assert!(p.can_overlap());
    assert!(!p.has_release());
    p.soften_end(5000);
    let mut before = vec![0; RATE * 2 * 3];
    p.buffers.lock().render(&mut before);
    assert!(!p.can_overlap());
    // Repeated fallback attempts must not restart at full volume.
    p.soften_end(5000);
    let mut end = vec![0; RATE * 2];
    p.buffers.lock().render(&mut end);
    assert!(before.last().unwrap().abs_diff(end[0]) <= 1);
    assert!(end[0] > 0 && end[0] < before[0]);
    assert_eq!(end.last(), Some(&0));
}

#[test]
fn automatic_request_ramps_keep_every_frame_on_both_devices() {
    let p = Playback::new();
    p.require_stream();
    p.volume(1., 1.);
    {
        let mut b = p.buffers.lock();
        b.mirror = Some(VecDeque::new());
        b.pcm.extend(12000i16.to_le_bytes().repeat(RATE * 2));
    }
    p.soften_start(5000, 1.);
    p.soften_end(5000);
    let mut samples = Vec::new();
    for _ in 0..100 {
        let mut b = p.buffers.lock();
        let mut own = [0; 882];
        let mut mirror = [0; 882];
        assert_eq!(b.render(&mut own), 441);
        assert_eq!(b.render_mirror(&mut mirror), 441);
        assert_eq!(own, mirror);
        samples.extend(own);
    }
    assert_eq!(samples[0], 0);
    assert_eq!(samples[RATE], 12000);
    assert_eq!(samples.last(), Some(&0));
    assert!(samples[..RATE].windows(2).all(|s| s[0] <= s[1]));
    assert!(samples[RATE..].windows(2).all(|s| s[0] >= s[1]));
    assert_eq!(p.heard(), 1.);
    assert_eq!(p.played(), 1.);
    assert_eq!(
        p.successor().buffers.lock().edges.apply([1000; 2], 0),
        [1000; 2]
    );
}

#[test]
fn priority_handoff_uses_buffered_pcm_only_and_honors_the_off_switch() {
    let p = Playback::new();
    p.airtime_block(false);
    p.buffers
        .lock()
        .pcm
        .extend(10000i16.to_le_bytes().repeat(RATE * 2));
    assert!(p.priority_fade(0, 30., None).is_none());
    let mut fade = p.priority_fade(5000, 30., None).unwrap();
    assert_eq!(fade.frames, RATE);
    let mut mix = fade.block();
    assert_eq!(mix([0; 2]), [10000; 2]);
    for _ in 1..RATE - 1 {
        mix([0; 2]);
    }
    assert_eq!(mix([1234; 2]), [1234; 2]);
}

fn pulse(seconds: usize, every: usize, phase: usize) -> Vec<u8> {
    let mut pcm = Vec::new();
    for i in 0..seconds * 100 {
        let level = if i % every == phase { 20000i16 } else { 350 };
        pcm.extend(level.to_le_bytes().repeat(RATE / 100 * 2));
    }
    pcm
}

#[test]
fn incompatible_drums_use_a_smooth_five_second_handoff() {
    let a = pulse(11, 50, 12);
    let b = pulse(11, 75, 31);
    let plan = Plan::new(&a, &b, RATE * 10).unwrap();
    assert_eq!(plan.info["matched"], false);
    assert_eq!(plan.frames, RATE * 5);
    assert!((plan.info["bass_width"].as_f64().unwrap() * 5. - 0.65).abs() < 0.001);
}

#[test]
fn strong_downbeats_land_together_even_if_the_nearest_beat_is_weak() {
    let accented = |offset: usize| {
        let mut bytes = vec![];
        for i in 0..800 {
            let level = if i % 50 != 10 {
                350i16
            } else if (i / 50 + offset).is_multiple_of(4) {
                20000
            } else {
                9200
            };
            bytes.extend(level.to_le_bytes().repeat(RATE / 100 * 2));
        }
        bytes
    };
    let plan = Plan::new(&accented(0), &accented(1), 6 * RATE).unwrap();
    assert_eq!(plan.info["matched"], true);
    // Starting at beat 4 would land a downbeat against a weak beat.
    assert_eq!((8 * RATE - plan.frames) % (RATE * 2), RATE / 2);
    let pivot = plan.info["pivot"].as_f64().unwrap() * plan.frames as f64 / RATE as f64;
    assert!(((pivot - 0.1).rem_euclid(0.5) - 0.25).abs() < 0.001);
}

#[test]
fn soft_background_is_trimmed_on_both_sides_only_with_a_rhythmic_body() {
    let mut dance = Vec::new();
    for i in 0..700 {
        let sample = if i % 50 < 8 { 20000i16 } else { 9700 };
        dance.extend(sample.to_le_bytes().repeat(RATE / 100 * 2));
    }
    let hiss = 310i16.to_le_bytes().repeat(RATE * 2);
    let a = [dance.clone(), hiss.clone()].concat();
    let b = [hiss.clone(), dance].concat();
    let plan = Plan::new(&a, &b, 5 * RATE).unwrap();
    assert_eq!(plan.info["matched"], true);
    assert_eq!(plan.info["outro"], 0.84);
    assert_eq!(plan.info["intro"], 0.92);
    assert!((4 * RATE..=5 * RATE).contains(&plan.frames));
    let sustained = [hiss, 12000i16.to_le_bytes().repeat(RATE * 2 * 7)].concat();
    assert_eq!(Plan::new(&a, &sustained, 5 * RATE).unwrap().leading, 0);
}

#[test]
fn confident_beats_align_and_drifting_beats_keep_a_smooth_overlap() {
    let outgoing = pulse(6, 50, 12);
    let incoming = pulse(6, 50, 31);
    let drifting = pulse(6, 75, 31);
    let plan = Plan::new(&outgoing, &incoming, 4 * RATE).unwrap();
    assert_eq!(plan.info["matched"], true);
    assert_eq!(plan.info["bpm_out"], 120);
    assert_eq!(plan.info["bpm_in"], 120);
    // At 120 BPM the initial 190 ms disagreement becomes zero.
    let start = 6 * RATE - plan.frames;
    assert_eq!((start / (RATE / 100) + 31) % 50, 12);
    assert_eq!(plan.frames, 369 * RATE / 100);
    let drift = Plan::new(&outgoing, &drifting, 4 * RATE).unwrap();
    assert_eq!(drift.info["matched"], false);
    assert_eq!(drift.info["bpm_in"], 80);
    assert_eq!(drift.frames, 4 * RATE);
    assert_eq!(drift.info["incoming"].as_array().unwrap().len(), 64);
}

#[test]
fn mix_levels_ignore_audio_on_both_sides_of_the_overlap() {
    let constant = |sample: i16, frames| sample.to_le_bytes().repeat(frames * 2);
    let quiet = constant(400, RATE);
    let loud = constant(4000, RATE);
    let reference = Plan::new(&quiet.repeat(4), &loud.repeat(2), RATE).unwrap();
    // The device cursor doesn't necessarily leave an exact number of 10 ms blocks.
    let tail = [constant(20000, 3 * RATE + 251), quiet].concat();
    let head = [loud, constant(15000, RATE)].concat();
    let actual = Plan::new(&tail, &head, RATE).unwrap();
    for field in ["bias", "pivot", "outgoing", "incoming"] {
        assert_eq!(actual.info[field], reference.info[field], "{field}");
    }
}

#[test]
fn beats_outside_the_mix_do_not_change_its_length_or_claim_a_match() {
    let held_note = 350i16.to_le_bytes().repeat(RATE * 2);
    let tail = [pulse(3, 50, 5), held_note.clone()].concat();
    let head = [held_note, pulse(3, 50, 6)].concat();
    for period in [50, 75] {
        let drums = pulse(4, period, 6);
        for (old, new) in [(&tail, &drums), (&drums, &head)] {
            let plan = Plan::new(old, new, RATE).unwrap();
            assert_eq!(plan.info["matched"], false);
            assert_eq!(plan.frames, RATE);
        }
    }
}

#[test]
fn half_and_double_time_align_actual_attacks_in_both_directions() {
    const HOP: usize = RATE / 100;
    for seconds in [5, 6, 10] {
        for slow in [100, 80, 60] {
            for (a, b) in [(slow, slow / 2), (slow / 2, slow)] {
                let tail = pulse(seconds + 1, a, 17);
                let head = pulse(seconds + 1, b, 6);
                let plan = Plan::new(&tail, &head, seconds * RATE).unwrap();
                assert_eq!(plan.info["matched"], true, "{a} -> {b} ({seconds} s)");
                assert_eq!(plan.info["bpm_out"], 6000 / a);
                assert_eq!(plan.info["bpm_in"], 6000 / b);
                assert!(plan.frames > seconds * RATE - slow / 2 * HOP);
                let start = ((seconds + 1) * RATE - plan.frames) / HOP;
                // Every slower beat coincides with every other faster beat.
                let coincidences = (0..plan.frames / HOP)
                    .filter(|t| (start + t) % a == 17 && t % b == 6)
                    .count();
                assert!(coincidences >= (plan.frames / HOP) / slow);
            }
        }
    }
}

#[test]
fn realistic_fractional_tempos_keep_their_beat_over_ten_seconds() {
    for tempo in [85, 110, 120, 126, 128, 134, 157, 175] {
        let mut onset = vec![0.; 1000];
        for i in 0..tempo {
            let at = 8 + (i as f64 * 6000. / tempo as f64).round() as usize;
            if at >= onset.len() {
                break;
            }
            onset[at] = 9000.;
        }
        assert!(
            bpm(&onset).is_some_and(|measured| measured.abs_diff(tempo) <= 1),
            "expected {tempo}, got {:?}",
            bpm(&onset)
        );
    }
}

#[test]
fn trim_sustained_silence_leave_quiet_notes_and_account_for_the_offset() {
    let silence = vec![0; RATE * FRAME / 2];
    let content = 40i16.to_le_bytes().repeat(RATE * 2);
    let intro = [silence.clone(), content.clone()].concat();
    let end = [content.clone(), silence.clone()].concat();
    let plan = Plan::new(&end, &intro, RATE / 2).unwrap();
    assert!((plan.offset() - 0.46).abs() < 0.00001);
    assert_eq!(plan.trailing, 46 * RATE / 100);
    assert_eq!(plan.frames, RATE / 2);
    assert_eq!(plan.info["bpm_in"], serde_json::Value::Null);
    assert!(Plan::new(&end, &silence, RATE).is_none());
    assert!(Plan::new(&content, &intro, 100).is_none());
}

fn mixed(from: [i16; 2], to: [i16; 2], smart: bool) -> Vec<[i16; 2]> {
    let bytes = |frame: [i16; 2]| {
        [frame[0].to_le_bytes(), frame[1].to_le_bytes()]
            .concat()
            .repeat(RATE)
    };
    let old = bytes(from);
    let plan = if smart {
        Plan::new(&old, &bytes(to), RATE / 2)
    } else {
        Plan::plain(RATE / 2)
    }
    .unwrap();
    let mut fade = Fade {
        pcm: old.into(),
        gain: None,
        edges: Edges::default(),
        index: 0,
        advance: 0,
        frames: plan.frames,
        recovery: plan.recovery,
        curve: plan.curve,
        sweep: plan.sweep,
        processing: plan.processing,
        low: [[0.; 2]; 2],
        limit: 1.,
    };
    let mut block = fade.block();
    (0..=plan.frames).map(|_| block(to)).collect()
}

#[test]
fn real_pcm_overlap_has_exact_edges_and_no_wrap_at_full_amplitude() {
    let old = [10000, 0];
    let new = [0, 10000];
    let mix = mixed(old, new, false);
    assert_eq!(mix[0], old);
    assert_eq!(mix[mix.len() - 2], new);
    assert_eq!(mix[mix.len() - 1], new);
    assert!(mix[RATE / 4].iter().all(|v| (7069..=7073).contains(v)));
    let full = mixed([32767, -32767], [32767, -32767], false);
    assert!(full.iter().all(|v| v[0] >= 32765 && v[1] <= -32765));
}

#[test]
fn bass_crosses_in_the_middle_and_loud_intros_get_a_gentler_entrance() {
    let mix = mixed([10000, 0], [0, 10000], true);
    assert!(mix[RATE / 8][1] < 5);
    assert!(mix[RATE / 4].iter().all(|v| (4995..=5005).contains(v)));
    assert!(mix[3 * RATE / 8][0] < 5);
    let loud = mixed([1000, 0], [0, 10000], true);
    assert!(loud[RATE / 4][1] < 6000);
    assert_eq!(loud[RATE / 2], [0, 10000]);
}

#[test]
fn crossfade_mirror_keeps_queued_audio_without_advancing_the_new_clock() {
    let mut buf = Buffers {
        mirror: Some(VecDeque::from([[100; 2], [200; 2]])),
        volume: [1.; 2],
        ..Default::default()
    };
    buf.pcm.extend(300i16.to_le_bytes().repeat(2));
    let mut frame = [0i16; 2];
    assert_eq!(buf.render(&mut frame), 1);
    for sample in [100, 200, 300] {
        assert_eq!(buf.render_mirror(&mut frame), 1);
        assert_eq!(frame, [sample; 2]);
        assert_eq!(buf.stream_frames, u64::from(sample == 300));
        assert_eq!(buf.stream_position, buf.stream_frames);
    }
}
