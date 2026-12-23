//! Reserve enough audio for the audible ending first. Confirm the cut
//! from both channels at EOF, even if a cached mono estimate was wrong.
use super::{FRAME, Plan, RATE, TAIL_SECONDS, analysis::faded_edge, head_bytes};

mod cues;
pub(crate) use cues::CueHints;

const HOP: usize = RATE / 100;

fn rms(bytes: &[u8]) -> f32 {
    let samples = bytes.as_chunks::<2>().0;
    let power = samples
        .iter()
        .map(|&s| f32::from(i16::from_le_bytes(s)).powi(2))
        .sum::<f32>();
    (power / samples.len() as f32).sqrt()
}

// 8 kHz mono from an already downloaded file. Err on the side of keeping
// a larger buffer. A phase cancellation here cannot cut stereo material.
pub(crate) fn estimate_ending(bytes: &[u8]) -> f64 {
    let levels: Vec<_> = bytes.rchunks_exact(160).map(rms).collect();
    let peak = levels.iter().copied().fold(0., f32::max);
    let gate = (peak * 0.18).max(80.);
    levels.iter().take_while(|&&v| v < gate).count() as f64 / 100.
}

// Count from the actual edge. Require signal on the other side, keep
// 40 ms of decay and never trim a window consisting entirely of silence.
fn silence(mut levels: impl Iterator<Item = f32>, minimum: usize) -> usize {
    match levels.position(|v| v >= 18.) {
        Some(n) if n >= minimum => n - 4,
        _ => 0,
    }
}

// Encoded silence can sit above the digital silence gate. Require a
// full second below both -46 dBFS and 3% of a sustained reference. A
// returning hit or a short break rules out cutting through that section.
fn runout(reversed: &[f32]) -> usize {
    let quiet = silence(reversed.iter().copied(), 15);
    if reversed.len() < 200 || reversed[quiet..].first().is_none_or(|&v| v >= 160.) {
        return quiet;
    }
    let mut ranked = reversed.to_vec();
    let at = ranked.len() - 100;
    let reference = *ranked.select_nth_unstable_by(at, f32::total_cmp).1;
    let gate = (reference * 0.03).min(160.);
    let noise = reversed.iter().take_while(|&&v| v < gate).count();
    if noise >= 100 {
        quiet.max(noise - 16)
    } else {
        quiet
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Mode {
    Ordinary,
    Smart,
    BeforeFade,
    Unmatched,
    // Source clocks were already trimmed by a verified pair reference.
    Fixed,
}

pub(super) fn plan(
    tail: &[u8],
    head: &[u8],
    max: usize,
    length: usize,
    mode: Mode,
    hints: CueHints,
) -> Option<Plan> {
    let mut levels: Vec<_> = tail.rchunks_exact(HOP * FRAME).map(rms).collect();
    let quiet = runout(&levels).max(cues::confirmed(&levels, hints.outro, true));
    let verified = hints.confirmed_intro(head);
    // Reading past the mark must not turn a short song's entire audible
    // section into a fade. Keep at least two thirds after the verified cut.
    let max = if verified > 0 && hints.incoming_seconds > 0. {
        let incoming = (hints.incoming_seconds * RATE as f64) as usize;
        max.min(incoming.saturating_sub(verified * HOP) / 3)
    } else {
        max
    };
    let leading = || {
        silence(
            head.as_chunks::<{ HOP * FRAME }>().0.iter().map(|b| rms(b)),
            75,
        )
        .max(verified)
            * HOP
    };
    // The standby may open after the last note. With verified EOF and
    // only silence left, start fading in now instead of waiting for EOF.
    let remaining = tail.len() / FRAME;
    if length >= remaining + RATE
        && remaining >= RATE / 2
        && levels.iter().all(|&v| v < 18.)
        && head
            .as_chunks::<{ HOP * FRAME }>()
            .0
            .iter()
            .any(|b| rms(b) >= 18.)
    {
        let skip = leading();
        let frames = max
            .min(2 * RATE)
            .min(remaining)
            .min(head.len() / FRAME - skip);
        let mut plan = Plan::plain(frames)?;
        plan.leading = skip;
        plan.trailing = remaining - frames;
        plan.info["intro"] = plan.offset().into();
        plan.info["outro"] = (plan.trailing as f64 / RATE as f64).into();
        return Some(plan);
    }
    levels.reverse();
    levels.truncate(levels.len() - quiet);
    let mut cut = quiet * HOP;
    let mut plan = if !matches!(mode, Mode::Ordinary) {
        // Exclude long silence before choosing a rhythm window. Otherwise
        // a short successor can limit the old track to pure silence.
        let end = tail.len() - cut * FRAME;
        let start = end.saturating_sub(head_bytes(TAIL_SECONDS));
        // Plan against the actual audio after the verified quiet lead-in.
        // Keep the offset in the source clock and in the handoff report.
        let skip = verified * HOP;
        let mut plan = Plan::analyze(
            &tail[start..end],
            &head[skip * FRAME..],
            max.min((length - cut) / 3),
            mode,
        )?;
        plan.leading += skip;
        plan.info["intro"] = plan.offset().into();
        plan
    } else {
        // Leave short pauses and sustained quiet arrangements intact.
        // A long natural release should overlap the next track while
        // there is still enough sound to mask its entrance.
        if max >= 2 * RATE {
            let fade = faded_edge(&levels, false);
            if fade > 0 {
                let part = &levels[levels.len() - fade..];
                let third = part.len() / 3;
                let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
                let last = mean(&part[part.len() - third..]);
                if last < 0.65 * mean(&part[..third]) || last < 80. {
                    cut += fade * HOP;
                }
            }
        }
        let leading = leading();
        let available = (tail.len() / FRAME - cut).min(head.len() / FRAME - leading);
        let frames = max.min(available).min((length - cut) / 3);
        let mut plan = Plan::plain(frames)?;
        plan.leading = leading;
        plan.info["intro"] = plan.offset().into();
        let end = tail.len() - cut * FRAME;
        balance(
            &mut plan,
            &tail[end - frames * FRAME..end],
            &head[leading * FRAME..][..frames * FRAME],
        );
        plan
    };
    plan.trailing += cut;
    plan.info["outro"] = (plan.trailing as f64 / RATE as f64).into();
    Some(plan)
}

// Equal power assumes equally loud sources. For very different levels,
// interpolate loudness in dB over the overlap instead of making most of
// the change in the first or last few hundred milliseconds.
fn balance(plan: &mut Plan, outgoing: &[u8], incoming: &[u8]) {
    let first = rms(&outgoing[..outgoing.len() / 2]);
    let last = rms(&incoming[incoming.len() / 2..]);
    if first.min(last) < 18. || plan.frames < RATE / 2 {
        return;
    }
    let ratio = (last / first).clamp(0.25, 4.);
    let weight = ((ratio.log2().abs() - 0.5) / 0.75).clamp(0., 1.);
    if weight == 0. {
        return;
    }
    let n = plan.curve.len() - 1;
    for (i, [out, input, ..]) in plan.curve.iter_mut().enumerate() {
        let t = i as f32 / n as f32;
        let u = t * t * (3. - 2. * t);
        let share = ((ratio.powf(2. * u) - 1.) / (ratio * ratio - 1.)).clamp(0., 1.);
        let power = (input.powi(2) * (1. - weight) + weight * share).clamp(0., 1.);
        *input = power.sqrt();
        *out = (1. - power).sqrt();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Buffers;

    fn block(value: i16, channel: usize, hops: usize) -> Vec<u8> {
        let mut frame = [0; FRAME];
        frame[2 * channel..2 * channel + 2].copy_from_slice(&value.to_le_bytes());
        frame.repeat(hops * HOP)
    }

    #[test]
    fn audible_overlap_precedes_a_long_silent_runout_in_both_modes() {
        let signal = |channel, hops| {
            let mut bytes = block(8000, channel, hops);
            for f in bytes.as_chunks_mut::<FRAME>().0.iter_mut().step_by(2) {
                f[2 * channel..2 * channel + 2].copy_from_slice(&(-8000i16).to_le_bytes());
            }
            bytes
        };
        let head = [block(0, 1, 80), signal(1, 750)].concat();
        for quiet in [860, 3400] {
            let tail = [signal(0, 1000), block(0, 0, quiet)].concat();
            for mode in [Mode::Ordinary, Mode::Smart, Mode::Unmatched] {
                let mut mix =
                    plan(&tail, &head, 5 * RATE, 90 * RATE, mode, CueHints::default()).unwrap();
                assert_eq!(mix.trailing, (quiet - 4) * HOP);
                assert_eq!(mix.leading, 76 * HOP);
                assert_eq!(mix.frames, 5 * RATE);
                let mut old = Buffers::default();
                old.pcm.extend(&tail[tail.len() - mix.target() * FRAME..]);
                let mut next = Buffers {
                    volume: [1., 1.],
                    ..Default::default()
                };
                mix.transfer(&mut old, &mut next, head.clone().into())
                    .unwrap();
                let mut samples = vec![0; mix.frames * 2];
                next.render(&mut samples);
                let mut both = 0;
                for frame in samples.as_chunks::<2>().0 {
                    if frame[0].abs() > 1600 && frame[1].abs() > 1600 {
                        both += 1;
                    }
                    assert!(
                        frame[0].abs().max(frame[1].abs()) > 3000,
                        "{frame:?}, mode={mode:?}"
                    );
                }
                assert!(both > 3 * RATE, "{both} frames, mode={mode:?}");
            }
        }
    }

    #[test]
    fn low_noise_and_a_late_standby_do_not_delay_the_next_song() {
        let body = block(8000, 0, 900);
        let tail = [body.clone(), block(190, 1, 860)].concat();
        let silence = block(0, 1, 700);
        for mode in [Mode::Ordinary, Mode::Smart, Mode::Unmatched] {
            let mix = plan(&tail, &body, 5 * RATE, 90 * RATE, mode, CueHints::default()).unwrap();
            assert!(mix.trailing >= 840 * HOP && mix.trailing < 860 * HOP);
            let late = plan(
                &silence,
                &body,
                5 * RATE,
                90 * RATE,
                mode,
                CueHints::default(),
            )
            .unwrap();
            assert_eq!(late.target(), 7 * RATE);
            assert_eq!(late.frames, 2 * RATE);
        }
    }

    #[test]
    fn stereo_confirmation_keeps_a_quiet_plateau_and_a_return_after_a_break() {
        let body = block(8000, 0, 1000);
        let low = block(1000, 0, 860);
        let gap = block(0, 0, 860);
        let wide = [4000i16.to_le_bytes(), (-4000i16).to_le_bytes()]
            .concat()
            .repeat(860 * HOP);
        let mono = [4000i16.to_le_bytes().repeat(8000), vec![0; 860 * 160]].concat();
        assert_eq!(estimate_ending(&mono), 8.6);
        for ending in [wide, low, [gap, block(8000, 1, 150)].concat()] {
            let tail = [body.clone(), ending].concat();
            for mode in [Mode::Ordinary, Mode::Smart, Mode::Unmatched] {
                let mix =
                    plan(&tail, &body, 5 * RATE, 90 * RATE, mode, CueHints::default()).unwrap();
                assert_eq!(mix.trailing, 0, "mode={mode:?}");
            }
        }
    }

    #[test]
    fn a_quieter_return_inside_a_long_fade_survives_both_modes() {
        let body = block(8000, 0, 1200);
        let tail = [
            body.clone(),
            block(3200, 0, 350),
            block(200, 1, 150),
            block(2400, 0, 250),
            block(270, 1, 200),
        ]
        .concat();
        for mode in [Mode::Ordinary, Mode::Smart, Mode::Unmatched] {
            let mix = plan(&tail, &body, 5 * RATE, 90 * RATE, mode, CueHints::default()).unwrap();
            assert!(mix.trailing < 200 * HOP, "lost the final notes in {mode:?}");
        }
    }

    #[test]
    fn ordinary_fade_starts_during_a_release_and_softens_large_level_changes() {
        let body = block(8000, 0, 800);
        let mut tail = body.clone();
        for i in (0..1000).rev() {
            tail.extend(block(i * 8, 0, 1));
        }
        let mix = plan(
            &tail,
            &body,
            5 * RATE,
            90 * RATE,
            Mode::Ordinary,
            CueHints::default(),
        )
        .unwrap();
        assert!(mix.trailing > 3 * RATE && mix.trailing < 7 * RATE);
        let quiet = block(1000, 1, 800);
        for (old, new) in [(&body, &quiet), (&quiet, &body)] {
            let mix = plan(
                old,
                new,
                5 * RATE,
                90 * RATE,
                Mode::Ordinary,
                CueHints::default(),
            )
            .unwrap();
            let (left, right) = (rms(old), rms(new));
            let step = |mix: &Plan| {
                let level = |i: usize| {
                    let [a, b, ..] = mix.curve[i];
                    20. * (a * left).hypot(b * right).log10()
                };
                (0..=180)
                    .step_by(20)
                    .map(|i| (level(i + 20) - level(i)).abs())
                    .fold(0., f32::max)
            };
            assert!(step(&mix) < 0.7 * step(&Plan::plain(5 * RATE).unwrap()));
        }
    }
}
