use super::*;

const HOP: usize = RATE / 100;

fn drum_loop(phase: usize, channel: usize, floor: i16, width: usize) -> Vec<u8> {
    let mut pcm = floor.to_le_bytes().repeat(6 * RATE * 2);
    for beat in (phase..6 * RATE).step_by(RATE / 2) {
        for i in beat..beat + width {
            let at = i * FRAME + channel * 2;
            pcm[at..at + 2].copy_from_slice(&(-20000i16).to_le_bytes());
        }
    }
    pcm
}

#[test]
fn sub_hop_hits_align_in_both_directions_with_partial_and_trimmed_edges() {
    for (x, y) in [(21, 321), (321, 21)] {
        let mut tail = vec![0; 97 * FRAME];
        tail.extend(drum_loop(12 * HOP + x, 0, 350, 80));
        tail.extend(vec![0; 50 * HOP * FRAME]);
        let mut head = vec![0; 25 * HOP * FRAME];
        head.extend(drum_loop(31 * HOP + y, 1, 350, 80));
        head.extend([0; 3]);
        let plan = Plan::new(&tail, &head, 4 * RATE).unwrap();
        assert_eq!(plan.info["matched"], true);
        assert_eq!((plan.leading, plan.trailing), (21 * HOP, 46 * HOP));
        // Check the actual signed PCM attacks, ignoring the silent channel.
        let start = tail.len() / FRAME - plan.target();
        let hits = |bytes: &[u8], from: usize, channel: usize| {
            bytes.as_chunks::<FRAME>().0[from..from + plan.frames]
                .iter()
                .enumerate()
                .filter_map(|(i, f)| (f[channel * 2 + 1] > 127).then_some(i))
                .collect::<Vec<_>>()
        };
        let outgoing = hits(&tail, start, 0);
        assert!(outgoing.len() >= 7 * 80);
        assert_eq!(outgoing, hits(&head, plan.leading, 1));
    }
}

#[test]
fn fine_alignment_never_exceeds_the_limit_or_chases_a_click_or_busy_bed() {
    let old = drum_loop(12 * HOP + 20, 0, 350, 80);
    let coarse = 369 * HOP;
    for (floor, width, max) in [(350, 80, coarse), (350, 1, 4 * RATE), (8200, 260, 4 * RATE)] {
        let new = drum_loop(31 * HOP + 160, 1, floor, width);
        let plan = Plan::new(&old, &new, max).unwrap();
        assert_eq!(plan.info["matched"], true);
        assert_eq!(plan.frames, coarse);
    }
}

#[test]
fn callback_lag_keeps_beats_on_the_same_frame_across_pause() {
    let frames = RATE / 2;
    let (leading, trailing, late) = (1000, 245, 573);
    let mut plan = Plan::plain(frames).unwrap();
    plan.info["matched"] = true.into();
    plan.leading = leading;
    plan.trailing = trailing;

    // Isolate the two attacks in opposite channels. The device consumed
    // 573 outgoing frames after the target, including a partial 10 ms hop.
    let mut old = Buffers::default();
    old.pcm.resize((frames + trailing - late) * FRAME, 0);
    let attack = frames / 2 - late;
    old.pcm[attack * FRAME + 1] = 50;
    let mut head = vec![0; (frames + leading) * FRAME + 3];
    head[(leading + frames / 2) * FRAME + 3] = 50;
    let next = Playback::new();
    let (written, seconds) = plan
        .transfer(&mut old, &mut next.buffers.lock(), head.clone().into())
        .unwrap();
    assert_eq!(written, (frames - late) * FRAME + 3);
    assert_eq!(seconds, (frames - late) as f64 / RATE as f64);
    assert_eq!(plan.leading, leading + late);
    assert_eq!(plan.info["matched"], true);
    assert_eq!(plan.info["intro"], plan.offset());

    let pause = attack - 10;
    let mut before = vec![0; 2 * pause];
    assert_eq!(next.buffers.lock().render(&mut before), pause);
    assert!(before.iter().all(|&s| s == 0));
    let (elapsed, fade) = next.park();
    let resume = ((plan.offset() + elapsed) * RATE as f64).round() as usize;
    assert_eq!(resume, leading + late + pause);
    let resumed = next.successor();
    resumed.resume_fade(fade);
    let mut b = resumed.buffers.lock();
    b.pcm.extend(&head[resume * FRAME..]);
    let mut after = [0; 40];
    assert_eq!(b.render(&mut after), 20);
    for (i, pair) in after.as_chunks::<2>().0.iter().enumerate() {
        assert_eq!([pair[0] > 0, pair[1] > 0], [i == 10; 2]);
    }
}

#[test]
fn unmatched_or_stalled_transition_keeps_the_planned_entrance() {
    for (matched, late, shaped) in [
        (false, 441, false),
        (false, 441, true),
        (true, RATE / 25 + 1, false),
    ] {
        let mut plan = Plan::plain(RATE).unwrap();
        plan.info["matched"] = matched.into();
        if shaped {
            plan.info["contour_db"] = 1.5.into();
        }
        let mut old = Buffers::default();
        old.pcm.resize((RATE - late) * FRAME, 0);
        let mut new = Buffers::default();
        let mut head = vec![0; RATE * FRAME];
        head[0] = 123;
        let (written, _) = plan.transfer(&mut old, &mut new, head.into()).unwrap();
        assert_eq!(written, RATE * FRAME);
        assert_eq!(new.pcm[0], 123);
        assert_eq!(plan.offset(), 0.);
        assert_eq!(plan.info["matched"], false);
    }
}

#[test]
fn incomplete_overlap_leaves_the_playing_buffer_intact() {
    for (tail, head) in [(RATE / 5, RATE), (RATE, RATE - 1)] {
        let mut plan = Plan::plain(RATE).unwrap();
        plan.leading = 45;
        plan.trailing = 29;
        plan.info["matched"] = true.into();
        let mut old = Buffers::default();
        let mut new = Buffers::default();
        old.pcm.resize((tail + plan.trailing) * FRAME, 0);
        let bytes = vec![0; (head + plan.leading) * FRAME];
        assert!(plan.transfer(&mut old, &mut new, bytes.into()).is_none());
        assert_eq!(old.pcm.len(), (tail + plan.trailing) * FRAME);
        assert_eq!(plan.leading, 45);
        assert!(new.pcm.is_empty() && new.fade.is_none());
    }
}
