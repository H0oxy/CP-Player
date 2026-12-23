//! Compare a later, repeating pickup against the opening on the same pair.
//! Use only measured attacks. A tempo estimate alone cannot move a clock.
use super::{
    Blend, Edge, HOP, Plan, RATE, Rhythm, Style, accent_error, can_retime, lead, phrase::Join, rms,
};
use crate::audio::{
    FRAME,
    crossfade::{TAIL_SECONDS, head_bytes},
};

// A pickup may repeat over changing instrumentation. Check two bands,
// and include the beginning and the material that would remain audible.
fn repeated(edge: &Edge<'_>, grid: &Rhythm, end: usize) -> bool {
    [4., 8., 16.].into_iter().any(|beats| {
        let lag = (beats * grid.beat).round() as usize;
        [&edge.levels, &edge.bass, &edge.treble]
            .into_iter()
            .filter(|s| {
                lag >= 100
                    && end >= lag * 2 + 2
                    && super::entrance::similar(&s[..end], end - lag - 2, lag, 0.10, 0.48)
            })
            .nth(1)
            .is_some()
    })
}

fn ratio(after: &[f32], before: &[f32]) -> f32 {
    rms(after) / rms(before).max(40.)
}

fn choose(
    old: &Edge<'_>,
    new: &Edge<'_>,
    a: &Rhythm,
    b: &Rhythm,
    max: usize,
    incoming: usize,
) -> Option<Join> {
    let n = old.levels.len();
    let mut best = f32::INFINITY;
    let mut chosen = None;
    // A centred voice before the pickup must survive even when the
    // percussion underneath it repeats.
    let first_lead = lead::entrance(new, new.levels.len()).unwrap_or(usize::MAX);
    for beats in [8., 16.] {
        let frames = (beats * b.beat * HOP as f64).round() as usize;
        let source = (beats * a.beat * HOP as f64).round() as usize;
        let source = if frames.abs_diff(source) < RATE / 40 {
            frames
        } else {
            source
        };
        if frames.max(source) > max || frames.min(source) < 5 * RATE / 2 {
            continue;
        }
        let left = (source + HOP) / (2 * HOP);
        let right = (frames + HOP) / (2 * HOP);
        for &y in &b.hits {
            let Some(skip) = y.checked_sub(right) else {
                continue;
            };
            if !(200..=1600).contains(&skip)
                || y >= first_lead
                || (skip * HOP + frames + RATE) > new.pcm.len()
                || new.quiet + skip * HOP + 3 * frames > incoming
            {
                continue;
            }
            let start = &new.levels[..skip];
            let pickup = &new.levels[skip..y];
            let body = &new.levels[y..y + right];
            let body_level = rms(body);
            let rise = ratio(body, pickup);
            let low = ratio(&new.bass[y..y + right], &new.bass[skip..y]);
            let ahead = ratio(&new.levels[y..y + right + 80], start);
            if rms(pickup) < 100.
                || rise < 0.92
                || ahead < 1.10
                || start
                    .chunks(50)
                    .any(|p| p.len() >= 25 && rms(p) > 1.30 * body_level)
                || !repeated(new, b, y)
            {
                continue;
            }
            // Prefer a sustained change near the swap over a lone
            // kick near the end of the phrase.
            let pulse = (b.beat * 1.5).round() as usize;
            let attack = ratio(&new.levels[y..y + pulse], &new.levels[y - pulse..y]);
            let contrast =
                rise.min(3.) + 0.35 * low.min(3.) + 0.35 * ahead.min(2.) + 0.8 * attack.min(3.);
            for &x in &a.hits {
                if x < left + 200 || x + left > n {
                    continue;
                }
                let cut = n - x - left;
                if cut > 800 {
                    continue;
                }
                let before = &old.levels[x - left..x];
                let body = rms(before);
                let drop = ratio(&old.levels[x..x + left], before);
                if drop > 1.16
                    || body < 180.
                    || (drop > 0.85 && rise < 1.25 && low < 1.5)
                    || (cut > 30
                        && (drop > 0.86
                            || old.levels[x + left..]
                                .chunks(50)
                                .any(|s| s.len() >= 20 && rms(s) > 0.88 * body)))
                {
                    continue;
                }
                let Some(error) = accent_error(a, b, x, y, x - left..x + left, skip..y + right)
                else {
                    continue;
                };
                let score = 1.6 * drop + error - contrast
                    + 0.00035 * (skip + cut) as f32
                    + if beats == 8. && frames < 4 * RATE {
                        0.25
                    } else {
                        0.
                    };
                if score < best {
                    best = score;
                    chosen = Some(Join {
                        cut,
                        skip,
                        frames,
                        source,
                        blend: Some(Blend {
                            style: Style::Lowpass,
                            center: 0.5,
                            width: 0.32 / beats as f32,
                            balance: [1.; 2],
                        }),
                    });
                }
            }
        }
    }
    chosen
}

pub(in crate::audio::crossfade) fn propose(
    base: &Plan,
    tail: &[u8],
    head: &[u8],
    max: usize,
    incoming: f64,
) -> Option<Vec<Plan>> {
    if max < 4 * RATE
        || base.leading > RATE / 2
        || base.target() + 2 * RATE > tail.len() / FRAME
        || base.info["simple"] == true
        || base.info.get("vocal_after").is_some()
        || base.info.get("loop_beats").is_some()
        || matches!(base.info["style"].as_str(), Some("drums" | "phrase"))
        || incoming < 10.
    {
        return None;
    }
    // If the opening has no global pulse, look for a local restart
    // using the outgoing beat as the clock.
    if let Some(bpm) = base.info["bpm_in"].as_u64()
        && let Some(old) = base.info["bpm_out"].as_u64()
        && old.max(bpm) as f64 > 1.08 * old.min(bpm) as f64 + 1.
    {
        return None;
    }
    let end = tail.len() - base.trailing * FRAME;
    let old = Edge::new(
        &tail[end.saturating_sub(head_bytes(TAIL_SECONDS))..end],
        false,
        0,
    )?;
    let new = Edge::new(head, true, 0)?;
    let (a, b) = (old.rhythm()?, new.rhythm());
    let remaining = (incoming * RATE as f64) as usize;
    let mut choices = vec![];
    if let Some(b) = &b
        && b.steady()
        && can_retime(a.beat, b.beat)
        && let Some(join) = choose(&old, &new, &a, b, max, remaining)
    {
        choices.push((join, "rise"));
    }
    if choices.is_empty() {
        choices = super::structure::select(
            &old,
            &new,
            &a,
            b.as_ref(),
            max,
            remaining,
            base.info["matched"] == true,
        );
    }
    let mut plans = vec![];
    for (join, kind) in choices {
        let mut plan = Plan::compose(
            &old,
            &new,
            (Some(a.clone()), b.clone()),
            (join.frames, b.is_some()),
            Some(join),
            None,
            None,
        )?;
        plan.trailing += base.trailing;
        if plan.target() + RATE * 2 > tail.len() / crate::audio::FRAME {
            continue;
        }
        plan.info["outro"] = (plan.trailing as f64 / RATE as f64).into();
        plan.info["musical_entry"] = true.into();
        plan.info["entry_section"] = kind.into();
        plans.push(plan);
    }
    (!plans.is_empty()).then_some(plans)
}

// Keep the imported span, but correct small phase differences between
// editions using audio on both sides of the proposed transition.
pub(in crate::audio::crossfade) fn aligned_reference(
    tail: &[u8],
    head: &[u8],
    span: usize,
    trim: usize,
    skip: usize,
    max: usize,
) -> Option<Plan> {
    let old = Edge::new(tail, false, 0)?;
    let new = Edge::new(head, true, 0)?;
    let (a, b) = (old.rhythm()?, new.rhythm()?);
    if !can_retime(a.beat, b.beat) || span < 2 * RATE {
        return None;
    }
    let speed = a.beat / b.beat;
    let source = (span as f64 * speed).round() as usize;
    let source = if span.abs_diff(source) < RATE / 40 {
        span
    } else {
        source
    };
    if source > max {
        return None;
    }
    let n = old.levels.len();
    let mut best = f32::INFINITY;
    let mut selected = None;
    for &y in &b.hits {
        let Some(start) = y.checked_sub((span + HOP) / (2 * HOP)) else {
            continue;
        };
        let lead = start * HOP + new.quiet;
        if lead.abs_diff(skip) > RATE / 3 {
            continue;
        }
        if start * HOP + span + RATE / 5 > new.pcm.len() {
            continue;
        }
        for &x in &a.hits {
            let end = x + (source + HOP) / (2 * HOP);
            if end > n || end * HOP < source + RATE {
                continue;
            }
            let cut = n - end;
            let target = old.quiet + cut * HOP + source;
            if target.abs_diff(trim + span) > RATE / 2 {
                continue;
            }
            let Some(error) = accent_error(
                &a,
                &b,
                x,
                y,
                end - source / HOP..end,
                start..start + span.div_ceil(HOP),
            ) else {
                continue;
            };
            let score =
                error + (lead.abs_diff(skip) + target.abs_diff(trim + span)) as f32 / RATE as f32;
            if score < best {
                best = score;
                selected = Some(Join {
                    cut,
                    skip: start,
                    source,
                    frames: span,
                    blend: Some(Blend {
                        style: Style::Lowpass,
                        center: 0.5,
                        width: 0.32 * b.beat as f32 * HOP as f32 / span as f32,
                        balance: [1.; 2],
                    }),
                })
            }
        }
    }
    Plan::compose(
        &old,
        &new,
        (Some(a), Some(b)),
        (span, true),
        Some(selected?),
        None,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn music(beat: usize, stronger: usize) -> Vec<u8> {
        (0..2000)
            .flat_map(|i| {
                let level: i16 = if i % beat < 6 { 3600 } else { 850 };
                let level = if i >= stronger { level * 2 } else { level };
                [level.to_le_bytes(), (-level).to_le_bytes()]
                    .concat()
                    .repeat(HOP)
            })
            .collect()
    }

    #[test]
    fn repeat_build_can_move_an_existing_lock_but_never_a_lead_or_a_short_track() {
        let a = music(50, 2000);
        let b = music(50, 1200);
        let mut plan = Plan::plain(8 * RATE).unwrap();
        plan.info = serde_json::json!({"matched":true,"bpm_in":120,"bpm_out":120});
        let next = propose(&plan, &a, &b, 12 * RATE, 100.).unwrap().remove(0);
        assert_eq!(next.info["matched"], true);
        assert!(next.leading >= 2 * RATE);
        assert_eq!(next.trailing, 0);
        assert!(next.center_beat.is_some());
        assert!(next.frames.abs_diff(4 * RATE) < HOP || next.frames.abs_diff(8 * RATE) < HOP);
        assert!(propose(&plan, &a, &b, 12 * RATE, 11.).is_none());
        assert!(propose(&plan, &a, &a, 12 * RATE, 100.).is_none());
        assert!(propose(&plan, &a, &music(40, 1200), 12 * RATE, 100.).is_none());
        plan.info["vocal_after"] = 2.5.into();
        assert!(propose(&plan, &a, &b, 12 * RATE, 100.).is_none());
        plan.info.as_object_mut().unwrap().remove("vocal_after");
        plan.leading = RATE;
        assert!(propose(&plan, &a, &b, 12 * RATE, 100.).is_none());
    }

    #[test]
    fn aligned_reference_needs_local_attacks_and_corrects_phase_in_both_recordings() {
        let a = music(50, 2000);
        let b = music(50, 1200);
        let plan = aligned_reference(
            &a,
            &b,
            4 * RATE,
            2 * RATE + 7 * HOP,
            8 * RATE + 9 * HOP,
            12 * RATE,
        )
        .unwrap();
        assert!(plan.target().abs_diff(6 * RATE) < 2 * HOP);
        assert!(plan.leading.abs_diff(8 * RATE) < 2 * HOP);
        assert!(plan.info["matched"] == true);
        assert!(
            aligned_reference(
                &a,
                &b[..6 * RATE * FRAME],
                4 * RATE,
                2 * RATE,
                8 * RATE,
                12 * RATE
            )
            .is_none()
        );
        assert!(
            aligned_reference(
                &a,
                &music(40, 1200),
                4 * RATE,
                2 * RATE,
                8 * RATE,
                12 * RATE
            )
            .is_none()
        );
    }
}
