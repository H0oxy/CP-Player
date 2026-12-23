//! Match sustained levels at the actual handoff. The device sees only
//! a gain table followed by one stereo-linked return to the source level.
use super::{FRAME, Plan, RATE};
use crate::audio::normalize::{Level, Meter};

const WINDOW: usize = RATE / 4;
const MAX_RETURN: usize = 8 * RATE;

struct Block {
    db: f32,
    peak: f32,
}

fn read(frame: &[u8; FRAME]) -> [i16; 2] {
    let [a, b, c, d] = *frame;
    [i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])]
}

// Estimate the level at a protected entrance without advancing the live
// meters. Only the incoming copy starts at a cue. Its discarded opening
// never reaches either the output or the normalizer.
pub(super) fn project_lead(pcm: &[u8], mut level: Level, incoming: Option<&Plan>) -> Vec<u8> {
    let mut measured = pcm.to_vec();
    let skip = incoming.map_or(0, |p| p.leading * FRAME);
    if let Some(plan) = incoming {
        level.protect_lead(plan.frames);
        level.prime(&pcm[skip..][..RATE / 100 * FRAME].to_vec().into());
    }
    for frame in measured[skip..].as_chunks_mut::<FRAME>().0 {
        let [l, r] = level.apply(read(frame));
        frame[..2].copy_from_slice(&l.to_le_bytes());
        frame[2..].copy_from_slice(&r.to_le_bytes());
    }
    measured
}

// Use a private copy of the streaming normalizer. Advancing the real
// meter here would cause a second correction when this audio is played.
fn blocks(pcm: &[u8], mut live: Option<Level>) -> Vec<Block> {
    let mut meters = [Meter::default(), Meter::default()];
    pcm.as_chunks::<FRAME>()
        .0
        .chunks(WINDOW)
        .map(|samples| {
            let mut energy = 0.;
            let mut peak = 0u16;
            for frame in samples {
                let raw = read(frame);
                let pair = live.as_mut().map_or(raw, |level| level.apply(raw));
                for (meter, sample) in meters.iter_mut().zip(pair) {
                    peak = peak.max(sample.unsigned_abs());
                    energy += meter.energy(sample);
                }
            }
            Block {
                db: 10. * (energy / samples.len() as f64).max(1e-10).log10() as f32 - 0.691,
                peak: f32::from(peak) / 32768.,
            }
        })
        .collect()
}

fn median(blocks: &[Block]) -> f32 {
    let mut levels: Vec<_> = blocks.iter().map(|b| b.db).collect();
    levels.sort_unstable_by(f32::total_cmp);
    (levels[(levels.len() - 1) / 2] + levels[levels.len() / 2]) * 0.5
}

pub(super) fn remaining(elapsed: usize, duration: usize) -> f32 {
    let t = (elapsed as f32 / duration as f32).min(1.);
    1. - t * t * (3. - 2. * t)
}

pub(super) fn adapt(
    plan: &mut Plan,
    tail: &[u8],
    head: &[u8],
    mut outgoing: Option<Level>,
    mut incoming: Option<Level>,
) {
    // The backing can be much quieter than the voice. The lead curve
    // already places the incoming source at unity before the first word.
    if plan.info.get("vocal_after").is_some() {
        return;
    }
    let head = &head[plan.leading * FRAME..];
    let recovery = (head.len() / FRAME)
        .saturating_sub(plan.frames + RATE / 10)
        .min(MAX_RETURN);
    if plan.frames < RATE || plan.source_frames() < RATE || recovery < 2 * RATE {
        return;
    }
    let start = tail.len() - plan.target() * FRAME;
    if let Some(level) = &mut outgoing {
        for frame in tail[..start].as_chunks::<FRAME>().0 {
            level.apply(read(frame));
        }
    }
    if let Some(level) = &mut incoming {
        level.prime(&head[..RATE / 100 * FRAME].to_vec().into());
    }
    let old = blocks(&tail[start..tail.len() - plan.trailing * FRAME], outgoing);
    let new = blocks(&head[..(plan.frames + recovery) * FRAME], incoming);
    let end = plan.frames / WINDOW;
    let from = median(&old[..old.len().min(8)]);
    let last = median(&old[old.len().saturating_sub(8)..]);
    let before = median(&new[end.saturating_sub(6)..end]);
    let after = median(&new[end..end + 8]);
    // Keep an intentional fade or a brief break intact. Require the
    // imbalance to persist on both sides of the last mixed frame.
    if from.min(last).min(before).min(after) < -44. || (last - from).abs() > 6. {
        return;
    }
    let gap = if from >= after {
        from.min(last) - before.max(after)
    } else {
        before.min(after) - from.max(last)
    };
    if gap <= 2.5 {
        return;
    }
    // A genuinely quiet opening can use extra headroom when there is
    // time for a slow return. Never apply this to a brief musical dip.
    let limit = if plan.info["simple"] != true
        && recovery >= 6 * RATE
        && from > after
        && (before - after).abs() < 3.
    {
        8.
    } else {
        6.
    };
    let mut db = (gap - 2.).min(limit).copysign(from - after);
    if db > 0. {
        // Even a quiet intro can contain a full-scale hit. Bound the
        // boost by the actual headroom as the correction wears off.
        for (i, block) in new.iter().enumerate() {
            let weight = remaining((i * WINDOW).saturating_sub(plan.frames), recovery);
            if block.peak > 0. && weight > 0. {
                let cap = 1. + (0.89 / block.peak - 1.).max(0.) / weight;
                db = db.min(20. * cap.log10());
            }
        }
        if db < 0.5 {
            return;
        }
    }
    let n = plan.curve.len() - 1;
    let amplitude = |db: f32| 10f32.powf(db / 20.);
    let ratio = amplitude(after - from);
    let correction = amplitude(db);
    for (i, [a, b, x, y]) in plan.curve.iter_mut().enumerate() {
        let t = i as f32 / n as f32;
        let u = t * t * (3. - 2. * t);
        // Steer combined power towards a gentle change in dB. Bound the
        // common trim so musical accents keep their original dynamics.
        let target = amplitude((after - from + db) * u);
        let predicted = a.hypot(*b * ratio * correction);
        let trim = (target / predicted.max(0.01)).clamp(0.8, 1.25);
        let scale = 1. + (trim - 1.) * (4. * u * (1. - u));
        *a *= scale;
        *x *= scale;
        *b *= scale * correction;
        *y *= scale * correction;
    }
    plan.recovery = recovery;
    plan.info["level_db"] = db.into();
    plan.info["recovery_seconds"] = (recovery as f64 / RATE as f64).into();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{Buffers, crossfade::blend::Blend};

    fn signal(level: i16, seconds: usize) -> Vec<u8> {
        [level, -level, -level, level]
            .map(i16::to_le_bytes)
            .as_flattened()
            .repeat(RATE * seconds / 2)
    }

    #[test]
    fn quiet_and_loud_entrances_return_to_unity_without_an_edge() {
        for (a, b, db) in [(6400, 1600, 6.), (1600, 6400, -6.)] {
            let tail = signal(a, 2);
            let head = signal(b, 11);
            let mut plan = Plan::plain(2 * RATE).unwrap();
            let midpoint = plan.curve[100][0];
            adapt(&mut plan, &tail, &head, None, None);
            assert_eq!(plan.info["level_db"], db);
            assert_ne!(plan.curve[100][0], midpoint);
            assert_eq!(plan.curve[0], [1., 0., 0., 0.]);
            assert_eq!(plan.recovery, MAX_RETURN);
            let mut old = Buffers {
                pcm: tail.into(),
                ..Default::default()
            };
            let mut next = Buffers {
                volume: [1., 1.],
                ..Default::default()
            };
            let (_, seconds) = plan.transfer(&mut old, &mut next, head.into()).unwrap();
            assert_eq!(seconds, 2.);
            let mut audio = vec![0; 2 * (plan.frames + plan.recovery + 5)];
            for block in audio.chunks_mut(1018) {
                assert_eq!(next.render(block), block.len() / 2);
            }
            assert!(next.fade.as_ref().unwrap().done());
            let at = |i: usize| audio[2 * i].abs();
            let end = plan.frames;
            assert_eq!(at(0), a);
            assert!(at(end - 2).abs_diff(at(end)) <= 1);
            assert!((f32::from(at(end)) - f32::from(b) * 10f32.powf(db as f32 / 20.)).abs() <= 1.);
            assert!(at(end + MAX_RETURN / 2).abs_diff(b) < at(end).abs_diff(b));
            assert_eq!(at(end + MAX_RETURN - 1), b);
            assert_eq!(at(end + MAX_RETURN + 1), b);
        }
    }

    #[test]
    fn extra_smart_headroom_requires_steady_support_and_a_long_return() {
        let tail = signal(6400, 2);
        for (quiet, after, db) in [(9, 1600, 8.), (5, 1600, 6.), (9, 1000, 6.)] {
            let head = [signal(1600, 2), signal(after, quiet)].concat();
            let mut plan = Plan::plain(2 * RATE).unwrap();
            plan.info["simple"] = false.into();
            adapt(&mut plan, &tail, &head, None, None);
            assert_eq!(plan.info["level_db"], db);
        }
        let mut head = signal(1600, 11);
        head[RATE * 3 * FRAME..][..2].copy_from_slice(&i16::MIN.to_le_bytes());
        let mut plan = Plan::plain(2 * RATE).unwrap();
        plan.info["simple"] = false.into();
        adapt(&mut plan, &tail, &head, None, None);
        assert_eq!(plan.recovery, 0);
    }

    #[test]
    fn no_correction_for_a_pause_noise_equal_levels_or_insufficient_lookahead() {
        let tail = signal(6400, 2);
        let mut hit = signal(1600, 8);
        hit[RATE * 3 * FRAME..][..2].copy_from_slice(&i16::MIN.to_le_bytes());
        for head in [
            signal(0, 6),
            signal(5, 6),
            signal(6200, 6),
            signal(900, 3),
            [signal(1600, 2), signal(6400, 4)].concat(),
            hit,
        ] {
            let mut plan = Plan::plain(2 * RATE).unwrap();
            let original = plan.curve.clone();
            adapt(&mut plan, &tail, &head, None, None);
            assert_eq!(plan.recovery, 0);
            assert_eq!(plan.curve, original);
            assert!(plan.info.get("level_db").is_none());
        }
    }

    #[test]
    fn projected_live_normalization_does_not_double_boost_the_same_intro() {
        let mut plan = Plan::plain(5 * RATE).unwrap();
        let tail = signal(6400, 6);
        let head = signal(1600, 11);
        adapt(
            &mut plan,
            &tail,
            &head,
            Some(Level::default()),
            Some(Level::default()),
        );
        assert_eq!(plan.recovery, 0);
    }

    #[test]
    fn recorded_sweep_preserves_filters_and_late_fallback_discards_gain() {
        let tail = signal(6400, 2);
        let head = signal(1600, 8);
        let mut plan = Plan::plain(2 * RATE).unwrap();
        plan.sweep = Some(Blend::overlap(0.25).prepare(&plan.curve, &mut plan.info));
        adapt(&mut plan, &tail, &head, None, None);
        plan.record_envelope();
        let rows = plan.info["envelope"].as_array().unwrap();
        assert_eq!(rows[0][5], 1.);
        assert_eq!(rows[100][4], 1.);
        assert!(rows[100][1].as_f64().unwrap() > 1.9);
        let mut old = Buffers {
            pcm: tail[RATE / 5 * FRAME..].to_vec().into(),
            ..Default::default()
        };
        let mut next = Buffers::default();
        plan.transfer(&mut old, &mut next, head.into()).unwrap();
        assert_eq!(next.fade.unwrap().recovery, 0);
        assert!(plan.info.get("level_db").is_none());
        assert!(plan.info.get("recovery_seconds").is_none());
        assert_eq!(plan.info["envelope"][100][1], 1.);
    }
}
