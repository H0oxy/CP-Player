//! Use disjoint stereo channels to keep total power constant while
//! changing the audible balance. A summed level check misses the swap.
use super::*;

fn exercise() -> (Vec<u8>, Vec<u8>, Plan) {
    let dry = |ch: usize| {
        let mut bytes = vec![0; 8 * RATE * FRAME];
        for (i, pair) in bytes.as_chunks_mut::<FRAME>().0.iter_mut().enumerate() {
            let angle = std::f64::consts::TAU * (400. + ch as f64 * 300.) * i as f64 / RATE as f64;
            let sample = (5000. * angle.sin()) as i16;
            pair[2 * ch..][..2].copy_from_slice(&sample.to_le_bytes());
        }
        bytes
    };
    let mut plan = Plan::plain(5 * RATE).unwrap();
    plan.info["simple"] = false.into();
    let n = plan.curve.len() - 1;
    for (i, row) in plan.curve.iter_mut().enumerate() {
        let t = i as f32 / n as f32;
        let phase = (0.5 * t + 0.5 * smooth((t - 0.4) / 0.2)) * std::f32::consts::FRAC_PI_2;
        let (b, a) = phase.sin_cos();
        *row = [a.max(0.), b, 0., 0.];
    }
    (dry(0), dry(1), plan)
}

#[test]
fn the_audible_balance_can_jump_even_when_total_power_stays_flat() {
    let (a, b, mut plan) = exercise();
    let before = plan.clone();
    let levels = (None, None);
    let initial = Trial::measure(&plan, &a, &b, &levels);
    assert!(
        initial.jump > 0.38 && initial.steps[0] < 0.2,
        "{:?}",
        (initial.jump, initial.steps)
    );
    audition(&mut plan, &a, &b, &levels);
    let selected = Trial::measure(&plan, &a, &b, &levels);
    assert!(
        selected.improves(&initial),
        "{:?}",
        (initial.score, selected.score, plan.info)
    );
    assert!(selected.jump + 0.05 < initial.jump);
    assert_eq!(plan.curve[0], before.curve[0]);
    assert_eq!(plan.curve.last(), before.curve.last());
    assert_eq!(plan.target(), before.target());
}

#[test]
fn independent_gains_preserve_the_bass_ratio_and_respect_headroom() {
    let (a, b, mut plan) = exercise();
    let mut trial = Trial::measure(&plan, &a, &b, &(None, None));
    trial.stems.peak = 32767.;
    for row in &mut plan.curve {
        row[2] = row[0] * 0.75;
        row[3] = row[1] * 0.3;
    }
    let old = plan.curve.clone();
    assert!(trial.balance(&mut plan, false));
    for (row, prev) in plan.curve.iter().zip(old) {
        assert!(row[0] <= prev[0] && row[1] <= prev[1]);
        assert!((row[2] - row[0] * 0.75).abs() < 0.00001);
        assert!((row[3] - row[1] * 0.3).abs() < 0.00001);
    }
}

#[test]
fn protect_existing_timing_and_skip_a_late_standby() {
    let mut plan = Plan::plain(3 * RATE).unwrap();
    plan.info["simple"] = false.into();
    let before = plan.curve.clone();
    let tail = vec![0; 6 * RATE * FRAME];
    // An empty head also confirms that no render was started.
    for mode in ["lead", "phrase", "drums", "carry"] {
        plan.info["volume_mode"] = mode.into();
        audition(&mut plan, &tail, &[], &(None, None));
    }
    plan.info["volume_mode"] = "slow".into();
    audition(&mut plan, &tail[..4 * RATE * FRAME], &[], &(None, None));
    assert_eq!(plan.curve, before);
}

#[test]
fn a_bright_entrance_can_open_gradually_on_a_locked_grid() {
    let tone = |incoming: bool, attack: f64| {
        let mut bytes = vec![0; 10 * RATE * FRAME];
        for (i, pair) in bytes.as_chunks_mut::<FRAME>().0.iter_mut().enumerate() {
            let t = i as f64 / RATE as f64;
            let main = if incoming { 710. } else { 460. };
            let treble = if incoming && t > 1.8 { attack } else { 260. };
            let sample = (5000. * (std::f64::consts::TAU * main * t).sin()
                + treble * (std::f64::consts::TAU * 6100. * t).sin())
                as i16;
            let ch = usize::from(incoming);
            pair[2 * ch..][..2].copy_from_slice(&sample.to_le_bytes());
        }
        bytes
    };
    let (a, b) = (tone(false, 0.), tone(true, 3900.));
    let mut plan = Plan::plain(7 * RATE).unwrap();
    plan.info["simple"] = false.into();
    plan.info["volume_mode"] = "phrase".into();
    let n = plan.curve.len() - 1;
    for (i, row) in plan.curve.iter_mut().enumerate() {
        let (y, x) = (std::f32::consts::FRAC_PI_2 * i as f32 / n as f32).sin_cos();
        *row = [x, y, 0., 0.];
    }
    let original = plan.clone();
    let levels = (None, None);
    audition(&mut plan, &a, &b, &levels);
    assert_eq!(plan.info["filter_mode"], "low_in");
    assert_eq!(plan.info["tone_match"], true);
    assert_eq!(plan.target(), original.target());
    assert_eq!(plan.offset(), original.offset());
    assert_eq!(plan.curve[0], original.curve[0]);
    assert_eq!(plan.curve[n], original.curve[n]);
    // The gentler attack would sound more even in the high band alone,
    // but shading it increases the worst 1 s loudness step.
    let mut quiet = original.clone();
    audition(&mut quiet, &a, &tone(true, 2600.), &levels);
    assert!(quiet.info.get("tone_match").is_none());
    let mut flat = original;
    audition(&mut flat, &a, &a, &levels);
    assert!(flat.info.get("tone_match").is_none());
}

#[test]
fn foreground_transfer_keeps_the_endpoint_gains_and_reduces_shared_midrange() {
    let tone = |hz: f64| {
        (0..10 * RATE)
            .flat_map(|i| {
                let v =
                    (5700. * (std::f64::consts::TAU * hz * i as f64 / RATE as f64).sin()) as i16;
                [v.to_le_bytes(), v.to_le_bytes()].concat()
            })
            .collect::<Vec<_>>()
    };
    let (a, b) = (tone(460.), tone(620.));
    let mut plan = Plan::plain(8 * RATE).unwrap();
    let levels = (None, None);
    let base = Trial::measure(&plan, &a, &b, &levels);
    let before = plan.curve.clone();
    separate(&mut plan, &base, &a, &b, &levels);
    let after = Trial::measure(&plan, &a, &b, &levels);
    assert!(masking(&after.stems) < masking(&base.stems) * 0.8);
    assert_eq!(before.first(), plan.curve.first());
    assert_eq!(before.last(), plan.curve.last());
    assert_eq!(plan.frames, 8 * RATE);
    assert_eq!(plan.leading + plan.trailing, 0);
}
