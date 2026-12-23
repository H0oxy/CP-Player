//! Compare complete arrangements on the same pair of source clocks.
//! Leave breaks, vocals and irregular grids to the original planner.
use super::{Filter, Levels, Plan, RATE, Render, Sweep, Trial, smooth};

pub(super) fn shape(plan: &mut Plan, hit: f32, period: f32, quick: bool) {
    let n = plan.curve.len() - 1;
    let correction = plan.curve[n][1].max(0.01);
    let attack = if quick {
        (0.8 * period).clamp(0.055, 0.16)
    } else {
        hit
    };
    for (i, row) in plan.curve.iter_mut().enumerate().take(n).skip(1) {
        let t = i as f32 / n as f32;
        let old = smooth((1. - t) / (1. - hit));
        let new = smooth(t / attack);
        // Keep the existing level correction and recovery gain. Normalize
        // both channels together to preserve the measured power envelope.
        let gain = row[0].hypot(row[1] / correction) / old.hypot(new);
        let a = gain * old;
        let b = gain * new * correction;
        row[0] = a;
        row[1] = b;
    }
    plan.info["volume_mode"] = if quick { "quick_in" } else { "overlap" }.into();
    bands(plan, hit, period, quick);
}

fn bands(plan: &mut Plan, hit: f32, period: f32, quick: bool) {
    // Finish handing over the sub band at the attack. Keep the two
    // upper bands together for much longer than the low-end crossover.
    let width = (0.32 * period).clamp(0.012, 0.065);
    let pivot = hit - width * 0.5;
    let n = plan.curve.len() - 1;
    for (i, [a, b, x, y]) in plan.curve.iter_mut().enumerate() {
        let t = i as f32 / n as f32;
        let swap = smooth(1. + (t - hit) / width);
        *x = *a * swap;
        *y = *b * (1. - swap);
    }
    let mode = if quick {
        Filter::HighIn
    } else {
        Filter::LowBoth
    };
    plan.processing.treble = None;
    plan.sweep = Some(Sweep::new(mode, hit, n + 1));
    plan.info["filter_mode"] = mode.name().into();
    plan.info["eq_mode"] = "middle".into();
    plan.info["bass"] = true.into();
    plan.info["pivot"] = pivot.into();
    plan.info["bass_width"] = width.into();
    plan.info["center_swap"] = true.into();
}

pub(super) fn select(
    plan: &mut Plan,
    base: &Trial,
    tail: &[u8],
    head: &[u8],
    levels: &Levels,
) -> bool {
    let Some((hit, period)) = plan.center_beat else {
        return false;
    };
    if plan.info["matched"] != true
        || plan.info["bass"] != true
        || plan.processing.effect.is_some()
        || period > 0.19
        || plan.info["pivot"]
            .as_f64()
            .is_some_and(|p| (p - f64::from(hit)).abs() > 0.12)
    {
        return false;
    }
    let mut best = base.score + 0.15;
    let mut winner = None;
    for quick in [false, true] {
        // With less than a bar on either side leave time to open the filter.
        if quick && (period > 0.125 || plan.frames < 4 * RATE) {
            continue;
        }
        let mut candidate = plan.clone();
        shape(&mut candidate, hit, period, quick);
        Render::new(&candidate, tail, head, levels).contour_above(&mut candidate, 1.5);
        let mut trial = Trial::measure(&candidate, tail, head, levels);
        // Keep the crossover on the same beat if the two parts compete.
        // Transfer listening-band power towards the more exposed soloist.
        if !quick && (trial.collision > base.collision + 0.012 || trial.jump > base.jump + 0.035) {
            let mut adjusted = candidate.clone();
            if trial.balance(&mut adjusted, true) {
                let check = Trial::measure(&adjusted, tail, head, levels);
                if check.preserves_levels(base) || check.score < trial.score {
                    candidate = adjusted;
                    trial = check;
                }
            }
        }
        // Prefer a gradual entrance on a close call. A quick entrance has
        // to beat the incumbent, including its foreground collision score.
        let score = trial.score + if quick { 0.12 } else { 0. };
        if trial.preserves_levels(base) && score < best {
            best = score;
            winner = Some(candidate);
            if !quick && best < base.score - 0.15 {
                break;
            }
        } else if !quick && winner.is_none() {
            // A crowded midrange may need the original level curve. Try
            // exchanging just the bass and filter on the same downbeat.
            let mut bands_only = plan.clone();
            bands(&mut bands_only, hit, period, false);
            let check = Trial::measure(&bands_only, tail, head, levels);
            if check.preserves_levels(base) && check.score < best {
                best = check.score;
                winner = Some(bands_only);
            }
        }
    }
    if let Some(selected) = winner {
        *plan = selected;
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::crossfade::{FRAME, strategy::audition};

    #[test]
    fn both_shapes_exchange_bass_at_the_attack_and_keep_the_dry_edges() {
        for (bpm, beats, quick) in [(180, 8, false), (160, 16, true), (106, 8, false)] {
            let mut plan = Plan::plain(RATE * 60 * beats / bpm).unwrap();
            let n = plan.curve.len() - 1;
            plan.curve[n][1] = 0.8;
            plan.recovery = 2 * RATE;
            let edges = [plan.curve[0], plan.curve[n]];
            shape(&mut plan, 0.5, 1. / beats as f32, quick);
            assert_eq!(plan.recovery, 2 * RATE);
            assert_eq!(edges, [plan.curve[0], plan.curve[n]]);
            let [a, b, x, y] = plan.curve[n / 2];
            assert!(a > 0.6 && b > 0.5 && (a - x).abs() < 0.001 && y == 0.);
            let [a, b, x, y] = plan.curve[n * 2 / 5];
            assert!(a > 0.6 && b > 0.4 && x == 0. && (b - y).abs() < 0.001);
            plan.record_envelope();
            let curve = &plan.info["envelope"];
            assert!(curve[0][5].as_f64().unwrap() > 0.99);
            assert_eq!(curve[50][5], 0.);
            assert_eq!(curve[100][4], if quick { 0. } else { 1. });
            assert_eq!(
                plan.info["filter_mode"],
                if quick { "high_in" } else { "low_both" }
            );
        }
    }

    #[test]
    fn short_locked_mix_can_replace_an_abrupt_swap_without_moving_either_song() {
        let signal = |channel: usize| {
            (0..6 * RATE)
                .flat_map(|i| {
                    let t = i as f32 / RATE as f32;
                    let sample = (6200. * (std::f32::consts::TAU * 410. * t).sin()) as i16;
                    let mut frame = [0; FRAME];
                    frame[channel * 2..][..2].copy_from_slice(&sample.to_le_bytes());
                    frame
                })
                .collect::<Vec<_>>()
        };
        let (a, b) = (signal(0), signal(1));
        let mut plan = Plan::plain(RATE * 8 / 3).unwrap();
        plan.info =
            serde_json::json!({"volume_mode":"drums","matched":true,"bass":true,"pivot":0.48});
        plan.center_beat = Some((0.5, 0.125));
        plan.leading = RATE / 4;
        plan.trailing = RATE / 2;
        let times = (plan.leading, plan.target(), plan.frames);
        let half = plan.curve.len() / 2;
        for (i, p) in plan.curve.iter_mut().enumerate() {
            *p = if i < half {
                [1., 0., 0., 0.]
            } else {
                [0., 1., 0., 0.]
            };
        }
        let mut vocal = plan.clone();
        vocal.info["vocal_after"] = 1.2.into();
        audition(&mut vocal, &a, &b, &(None, None));
        assert_eq!(vocal.curve, plan.curve);
        audition(&mut plan, &a, &b, &(None, None));
        assert_eq!(plan.info["center_swap"], true);
        assert_eq!(plan.info["matched"], true);
        assert_eq!((plan.leading, plan.target(), plan.frames), times);
    }
}
