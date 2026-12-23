//! Both songs begin and finish with the same tone. A contrasting part
//! appears only inside the blend, in one channel at a time.
use super::*;
use crate::audio::crossfade::FRAME;

fn sound(incoming: bool, accent: std::ops::Range<f64>, amplitude: f64) -> Vec<u8> {
    let mut bytes = vec![0; 9 * RATE * FRAME];
    for (i, pair) in bytes.as_chunks_mut::<FRAME>().0.iter_mut().enumerate() {
        let t = i as f64 / RATE as f64;
        let position = if incoming { t } else { 9. - t };
        let phase = std::f64::consts::TAU * t;
        let mut sample = 5000. * (520. * phase).sin();
        if accent.contains(&position) {
            sample += amplitude * (5700. * phase).sin();
        }
        let ch = usize::from(incoming);
        pair[2 * ch..][..2].copy_from_slice(&(sample as i16).to_le_bytes());
    }
    bytes
}

fn blend() -> Plan {
    let mut plan = Plan::plain(7 * RATE).unwrap();
    let n = plan.curve.len() - 1;
    for (i, row) in plan.curve.iter_mut().enumerate() {
        let (y, x) = (std::f32::consts::FRAC_PI_2 * i as f32 / n as f32).sin_cos();
        *row = [x, y, 0., 0.];
    }
    plan
}

#[test]
fn similar_endpoints_can_hide_a_sustained_bright_part_on_either_side() {
    let levels = (None, None);
    for incoming in [true, false] {
        let a = sound(false, 1.3..3.1, if incoming { 0. } else { 3500. });
        let b = sound(true, 1.3..3.1, if incoming { 3500. } else { 0. });
        let mut plan = blend();
        let initial = plan.clone();
        let before = Trial::measure(&plan, &a, &b, &levels);
        let edges = endpoints(&before.stems).unwrap();
        assert!((edges[0] - edges[1]).abs() < 0.5);
        let old = deviation(&before.stems, edges).unwrap();
        match_edges(&mut plan, &before, &a, &b, &levels);
        let after = Trial::measure(&plan, &a, &b, &levels);
        let new = deviation(&after.stems, edges).unwrap();
        assert_eq!(
            plan.info["filter_mode"],
            if incoming { "low_in" } else { "low_out" }
        );
        assert!(after.preserves_levels(&before));
        assert!(new.contrast < old.contrast * 0.9);
        assert!(new.error < old.error && new.step < old.step);
        assert_eq!(plan.target(), initial.target());
        assert_eq!(plan.offset(), initial.offset());
        assert_eq!(plan.curve.first(), initial.curve.first());
        assert_eq!(plan.curve.last(), initial.curve.last());
        let mut sweep = plan.sweep.unwrap();
        assert_eq!(sweep.process([1., 0.], 0, 0, 0.), [1., 0.]);
        // Feed the intervening fade so the outgoing filter can settle.
        for i in 0..plan.frames {
            let t = i as f32 * (plan.curve.len() - 1) as f32 / plan.frames as f32;
            let k = t as usize;
            let frame = [0, 1]
                .map(|s| plan.curve[k][s] * (1. - t.fract()) + plan.curve[k + 1][s] * t.fract());
            sweep.process(frame, 0, k, t.fract());
        }
        let [old, new] = sweep.process([0., 1.], 0, plan.curve.len() - 2, 1.);
        assert_eq!(new, 1.);
        assert!(old.abs() < 0.0001);
    }
}

#[test]
fn one_short_accent_does_not_change_the_filter() {
    let levels = (None, None);
    let a = sound(false, 0.0..0.0, 0.);
    let b = sound(true, 2.5..2.62, 15000.);
    let mut plan = blend();
    let before = Trial::measure(&plan, &a, &b, &levels);
    let original = deviation(&before.stems, endpoints(&before.stems).unwrap()).unwrap();
    assert!(original.bright[1] > 0 && original.bright[1] < 13);
    match_edges(&mut plan, &before, &a, &b, &levels);
    assert!(plan.sweep.is_none());
}
