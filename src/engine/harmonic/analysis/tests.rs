use super::*;

#[test]
fn long_quiet_edges_require_sustained_audio_in_the_window() {
    let mut levels = vec![0.; 2400];
    assert!(edge(&levels, true).is_none());
    levels[2000] = 12000.;
    assert!(edge(&levels, true).is_none());
    for noise in [0., 30.] {
        levels.fill(noise);
        levels[..100].fill(2000.);
        let boundary = edge(&levels, true).unwrap();
        assert_eq!((boundary.quiet, boundary.trim), (230, 2300));
        levels.reverse();
        let boundary = edge(&levels, false).unwrap();
        assert_eq!((boundary.quiet, boundary.trim), (230, 2300));
    }
}

#[test]
fn quiet_music_is_included_in_the_join_but_the_soft_duration_is_still_reported() {
    let mut levels = vec![6000.; 2400];
    levels[..100].fill(10.);
    levels[100..800].fill(1100.);
    for tail in [false, true] {
        let boundary = edge(&levels, tail).unwrap();
        assert_eq!((boundary.quiet, boundary.trim), (80, 100));
        levels.reverse();
    }
    // A genuine swell has little support at its outer end.
    for (i, block) in levels[100..800].iter_mut().enumerate() {
        *block = i as f32 * 3.;
    }
    assert_eq!(edge(&levels, false).unwrap().trim, 800);
}

#[test]
fn one_peak_cannot_make_both_edges_look_twenty_db_quieter() {
    let mut head = [2000.; 1200];
    let tail = [1800.; 1200];
    head[300] = 30000.;
    assert_eq!(reference(&head, &tail), 3000.);
    head[301..321].fill(16000.);
    assert_eq!(reference(&head, &tail), 24000.);
}

#[test]
fn octave_consensus_prefers_the_supported_pulse_over_an_unrelated_median() {
    assert_eq!(consensus(&mut []), None);
    assert_eq!(consensus(&mut [126]), Some(126));
    assert_eq!(consensus(&mut [79, 80, 120, 159, 160, 160]), Some(160));
    assert_eq!(consensus(&mut [80, 80, 121, 160]), Some(80));
    assert_ne!(consensus(&mut [80, 119, 160]), Some(119));
}

fn signature(note: usize, high: f32) -> EdgeProfile {
    let mut notes = [0.; 12];
    notes[note] = 1.;
    EdgeProfile {
        bpm: None,
        key: None,
        level: 7,
        bass: 34,
        shape: None,
        spectrum: Some(Spectrum::new(notes, high)),
    }
}

fn cadence(bands: [&[f32]; 3], tail: bool) -> (EdgeProfile, Option<tempo::Evidence>) {
    let (bpm, shape, evidence) = tempo::measure(bands, tail, 2000.);
    (
        EdgeProfile {
            bpm,
            shape: Some(shape),
            ..signature(4, 0.3)
        },
        evidence,
    )
}

#[test]
fn repeated_dotted_votes_do_not_override_the_local_pulse() {
    let mut levels = vec![200.; 2400];
    let mut band = vec![110.; 2400];
    for i in (10..2400).step_by(75) {
        levels[i..i + 2].fill(2000.);
    }
    for (j, i) in (10..2400).step_by(25).enumerate() {
        band[i..i + 2].fill(if j % 2 == 0 { 460. } else { 310. });
    }
    let bands = [&levels[..], &band, &band];
    let votes: Vec<_> = levels.chunks(1000).filter_map(bpm).collect();
    assert_eq!(votes, vec![80; 3]);
    let (bpm, head, tail) = tempo::resolve(
        votes,
        Some(cadence(bands, false)),
        Some(cadence(bands, true)),
    );
    assert_eq!(bpm, Some(120));
    assert_eq!(head.unwrap().bpm, bpm);
    assert_eq!(tail.unwrap().bpm, bpm);
}

#[test]
fn missing_local_beats_cannot_be_borrowed_from_a_different_section() {
    let mut levels = vec![200.; 2400];
    for i in (10..1200).step_by(50) {
        levels[i..i + 2].fill(2000.);
    }
    let bands = [&levels[..]; 3];
    let (bpm, head, tail) = tempo::resolve(
        vec![60, 120, 80],
        Some(cadence(bands, false)),
        Some(cadence(bands, true)),
    );
    assert_eq!(bpm, Some(120));
    assert_eq!(head.unwrap().bpm, bpm);
    assert_eq!(tail.unwrap().bpm, None);
    assert!(!tail.unwrap().shape.unwrap().steady);
}

#[test]
fn wide_windows_preserve_tempo_changes_and_half_time() {
    let mut levels = vec![200.; 2400];
    for (range, beat) in [(0..1200, 100), (1200..2400, 40)] {
        for i in range.skip(10).step_by(beat) {
            levels[i..i + 2].fill(2000.);
        }
    }
    let bands = [&levels[..]; 3];
    let (bpm, head, tail) = tempo::resolve(
        vec![120, 120, 80, 80, 80],
        Some(cadence(bands, false)),
        Some(cadence(bands, true)),
    );
    assert_eq!(bpm, Some(120));
    assert_eq!(head.unwrap().bpm, Some(60));
    assert_eq!(tail.unwrap().bpm, Some(150));
}

#[test]
fn a_lone_unsteady_local_pulse_stays_local() {
    let mut levels = vec![200.; 1200];
    for i in (10..1200).step_by(50) {
        levels[i..i + 2].fill(2000.);
    }
    let (mut edge, evidence) = cadence([&levels[..]; 3], true);
    edge.shape.as_mut().unwrap().steady = false;
    let (bpm, _, tail) = tempo::resolve(vec![], None, Some((edge, evidence)));
    assert_eq!(bpm, None);
    assert_eq!(tail.unwrap().bpm, Some(120));
}

#[test]
fn scattered_attacks_cannot_confirm_an_unsupported_tempo() {
    let mut levels = vec![200.; 1200];
    for i in [
        10, 64, 84, 138, 158, 173, 207, 262, 316, 357, 366, 373, 407, 437, 466, 499, 545, 592, 645,
        678, 734, 782, 861, 889, 926, 954, 987, 1006, 1056, 1143, 1179,
    ] {
        levels[i..i + 2].fill(820.);
    }
    let bands = [&levels[..]; 3];
    let (bpm, head, tail) = tempo::resolve(
        vec![127, 127],
        Some(cadence(bands, false)),
        Some(cadence(bands, true)),
    );
    assert_eq!(bpm, None);
    assert_eq!(head.unwrap().bpm, None);
    assert_eq!(tail.unwrap().bpm, None);
}

#[test]
fn pitch_and_brightness_distinguish_edges_with_no_key_or_tempo() {
    let exit = signature(5, 0.1);
    let bridge = Profile {
        head: Some(signature(1, 0.5)),
        tail: Some(exit),
        intro: Some(0),
        outro: Some(0),
        ..Default::default()
    };
    let rows = [json!({}), json!({}), json!({})];
    for other in [signature(1, 0.1), signature(5, 0.5)] {
        let next = |head| Profile {
            head: Some(head),
            tail: Some(other),
            ..bridge
        };
        let (_, order) = arrange(&rows, &[bridge, next(other), next(exit)]).unwrap();
        assert_eq!(order, [0, 2, 1]);
    }
}

#[test]
fn a_fading_four_bar_exit_prefers_a_steady_entrance_with_similar_tone() {
    let edge = |period, tail, dip| {
        let exchange = if tail { 1200 - 8 * period } else { 8 * period };
        let levels: Vec<_> = (0..1200)
            .map(|i| {
                let quiet = if tail {
                    i >= exchange + 10
                } else {
                    i < exchange + 10
                };
                let gain = if dip && quiet { 0.4 } else { 1. };
                gain * if i % period == 10 { 10000. } else { 1200. }
            })
            .collect();
        let (bpm, shape) = preview::measure(&levels, &[0.; 1200], &[0.; 1200], tail, 10000.);
        assert!(shape.steady);
        EdgeProfile {
            bpm,
            shape: Some(shape),
            ..signature(4, 0.3)
        }
    };
    let exit = edge(50, true, true);
    let entry = edge(49, false, false);
    assert_eq!((exit.bpm, entry.bpm), (Some(120), Some(122)));
    let from = Profile {
        bpm: exit.bpm,
        tail: Some(exit),
        ..Profile::default()
    };
    let score = |head| {
        from.penalty(Profile {
            bpm: entry.bpm,
            head: Some(head),
            ..Profile::default()
        })
    };
    let active = score(entry);
    assert!(active < score(edge(50, false, true)));
    assert!(active < score(EdgeProfile { bpm: None, ..entry }));
    assert!(
        active
            < score(EdgeProfile {
                bpm: Some(60),
                ..entry
            })
    );
    assert!(
        active
            < score(EdgeProfile {
                bass: 82,
                spectrum: signature(4, 0.08).spectrum,
                ..entry
            })
    );
}

#[test]
fn old_profiles_remain_usable_and_can_be_enriched_on_playback() {
    let pcm = 1700i16.to_le_bytes().repeat(2 * RATE);
    let fresh = measure(&pcm, None, true);
    assert!(fresh.detailed());
    let mut saved = json!(fresh);
    for side in ["head", "tail"] {
        saved[side].as_object_mut().unwrap().remove("spectrum");
    }
    let old: Profile = serde_json::from_value(saved).unwrap();
    assert!(old.valid_values());
    assert!(!old.detailed());
    assert_eq!(old.penalty(fresh), old.penalty(old));
    assert_eq!(fresh.penalty(old), old.penalty(old));
    assert!(fresh.annotate(json!({})).get("spectrum").is_none());
}

#[test]
fn track_tempo_only_breaks_ties_when_a_local_pulse_is_uncertain() {
    let levels: Vec<_> = (0..560)
        .map(|i| if i % 50 == 10 { 10000. } else { 1200. })
        .collect();
    let (bpm, shape) = preview::measure(&levels, &[0.; 560], &[0.; 560], false, 10000.);
    assert!(shape.steady);
    let edge = EdgeProfile {
        bpm,
        shape: Some(shape),
        ..signature(4, 0.3)
    };
    let a = Profile {
        bpm,
        head: Some(edge),
        tail: Some(edge),
        ..Default::default()
    };
    let b = Profile {
        bpm: Some(150),
        ..a
    };
    assert_eq!(a.penalty(a), a.penalty(b));
    let mut tentative = a;
    tentative
        .tail
        .as_mut()
        .unwrap()
        .shape
        .as_mut()
        .unwrap()
        .steady = false;
    assert!(tentative.penalty(a) < tentative.penalty(b));
}

#[test]
fn matching_subdivision_wins_over_the_same_tempo_and_average_spectrum() {
    // All tracks have an identical 120 BPM kick. The candidate hats
    // are either on that beat or half a beat later.
    let band = |offset, base, peak| -> Vec<f32> {
        (0..1200)
            .map(|i| if i % 50 == offset { peak } else { base })
            .collect()
    };
    let levels = band(10, 1100., 8000.);
    let bass = band(10, 500., 5500.);
    let edge = |offset, tail| {
        let high = band(offset, 90., 1200.);
        let (bpm, shape) = preview::measure(&levels, &bass, &high, tail, 8000.);
        assert_eq!(bpm, Some(120));
        assert!(shape.steady);
        EdgeProfile {
            bpm,
            shape: Some(shape),
            ..signature(4, 0.3)
        }
    };
    let tracks = [json!({}), json!({}), json!({})];
    let row = |offset| Profile {
        head: Some(edge(offset, false)),
        tail: Some(edge(10, true)),
        bpm: Some(120),
        intro: Some(0),
        outro: Some(0),
        ..Default::default()
    };
    let profiles = [row(10), row(35), row(10)];
    assert!(profiles[0].penalty(profiles[2]) < profiles[0].penalty(profiles[1]));
    // The full order should also improve. Give both successors their own
    // outgoing pattern so the mismatched incoming part can go last.
    let mut profiles = profiles;
    profiles[1].tail = Some(edge(35, true));
    assert_eq!(arrange(&tracks, &profiles).unwrap().1, [0, 2, 1]);
    let mut previous = json!(profiles);
    for row in previous.as_array_mut().unwrap() {
        row["measurement_version"] = json!(2);
        for side in ["head", "tail"] {
            row[side]["shape"]
                .as_object_mut()
                .unwrap()
                .remove("windows");
        }
    }
    let old: [Profile; 3] = serde_json::from_value(previous).unwrap();
    assert!(old.iter().all(|p| p.valid_values() && !p.detailed()));
    assert_eq!(old[0].penalty(old[1]), old[0].penalty(old[2]));
    assert_eq!(arrange(&tracks, &old).unwrap().1, [0, 1, 2]);
}
