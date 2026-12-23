//! Check what the device would actually mix, including the low end,
//! filter sweeps and the gain return. Only private copies advance here.
use super::{FRAME, Plan, RATE, smooth};
use crate::audio::{
    crossfade::{Fade, ending::Mode},
    normalize::{Level, Meter},
};
use std::collections::VecDeque;

mod audition;
pub(in crate::audio::crossfade) use audition::{audition, best_pickup};
mod rise;
#[cfg(test)]
mod tests;

type Levels = (Option<Level>, Option<Level>);
const HOP: usize = RATE / 20;

#[derive(Default, Clone, Copy)]
struct Window {
    weighted: f32,
    raw: f32,
    peak: f32,
}

fn sample([a, b, c, d]: [u8; FRAME]) -> [i16; 2] {
    [i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])]
}

struct Render {
    blocks: Vec<Window>,
    start: usize,
    count: usize,
}

impl Render {
    fn new(plan: &Plan, tail: &[u8], head: &[u8], levels: &Levels) -> Self {
        Self::through(plan, tail, head, levels, plan.frames)
    }

    fn through(plan: &Plan, tail: &[u8], head: &[u8], levels: &Levels, end: usize) -> Self {
        Self::inspect(plan, tail, head, levels, end, |_, _| {})
    }

    fn inspect(
        plan: &Plan,
        tail: &[u8],
        head: &[u8],
        levels: &Levels,
        end: usize,
        observe: impl FnMut([f32; 2], [f32; 2]),
    ) -> Self {
        let start = tail.len() / FRAME - plan.target();
        let begin = start.saturating_sub(RATE);
        let prefix = &tail[..start * FRAME];
        let head = &head[plan.leading * FRAME..];
        let (mut out, mut input) = levels.clone();
        let mut meters = [Meter::default(), Meter::default()];
        let mut blocks = Vec::new();
        let mut w = Window::default();
        let mut at = 0;
        let mut push = |frame: [i16; 2]| {
            for (s, m) in frame.into_iter().zip(&mut meters) {
                w.raw += f32::from(s).powi(2);
                w.weighted += m.energy(s) as f32;
                w.peak = w.peak.max(f32::from(s.unsigned_abs()));
            }
            at += 1;
            if at == HOP {
                blocks.push(std::mem::take(&mut w));
                at = 0;
            }
        };
        let margin = (start - begin) / HOP;
        let from = start - margin * HOP;
        // Project both live normalizers on their own source clocks.
        if let Some(level) = &mut out {
            for &frame in prefix[..from * FRAME].as_chunks::<FRAME>().0 {
                level.apply(sample(frame));
            }
        }
        for &frame in prefix[from * FRAME..].as_chunks::<FRAME>().0 {
            let pair = sample(frame);
            push(out.as_mut().map_or(pair, |level| level.apply(pair)));
        }
        if let Some(level) = &mut input {
            level.prime(&VecDeque::from(head[..RATE / 100 * FRAME].to_vec()));
        }
        let pcm = plan.retimed.as_ref().map_or_else(
            || tail[start * FRAME..][..plan.frames * FRAME].to_vec().into(),
            |(_, bytes)| bytes.clone(),
        );
        let mut fade = Fade {
            pcm,
            gain: out.map(|v| crate::audio::normalize::LiveGain(std::sync::Arc::new(v.into()))),
            edges: Default::default(),
            index: 0,
            advance: 0,
            frames: plan.frames,
            recovery: plan.recovery,
            curve: plan.curve.clone(),
            sweep: plan.sweep.clone(),
            processing: plan.processing.clone(),
            low: [[0.; 2]; 2],
            limit: 1.,
        };
        let mut mix = fade.observed(observe);
        for &frame in head.as_chunks::<FRAME>().0.iter().take(end + RATE) {
            let pair = sample(frame);
            push(mix(input.as_mut().map_or(pair, |level| level.apply(pair))));
        }
        Self {
            blocks,
            start: margin,
            count: plan.frames / HOP,
        }
    }

    fn cost(&self) -> f32 {
        self.changes().0
    }

    fn changes(&self) -> (f32, [f32; 2]) {
        // Check adjacent 400 ms and 1 s windows in both the listening
        // band and full-band power. A kick alone must not pick the fade.
        let mut cost = 0.;
        let mut weighted = [0f32; 2];
        for (k, (span, weight)) in [(8, 0.38), (20, 0.62)].into_iter().enumerate() {
            if self.blocks.len() < 2 * span {
                continue;
            }
            let last = (self.start + self.count).min(self.blocks.len() - span);
            let mut largest = 0f32;
            for i in self.start.max(span)..=last {
                let left = &self.blocks[i - span..i];
                let right = &self.blocks[i..i + span];
                let ratio = |read: fn(&Window) -> f32| {
                    let a = left.iter().map(read).sum::<f32>();
                    let b = right.iter().map(read).sum::<f32>();
                    (10. * (a.max(1e-8) / b.max(1e-8)).log10()).abs()
                };
                let step = ratio(|w| w.weighted);
                weighted[k] = weighted[k].max(step);
                largest = largest.max(0.75 * step + 0.25 * ratio(|w| w.raw));
            }
            cost += weight * largest;
        }
        (cost, weighted)
    }

    fn contour(&mut self, plan: &mut Plan) -> f32 {
        self.contour_above(plan, 2.4)
    }

    fn contour_above(&mut self, plan: &mut Plan, threshold: f32) -> f32 {
        let base = self.cost();
        if base <= threshold
            || self.count < 50
            || self.start < 10
            || self.blocks.len() < self.start + self.count + 10
        {
            return base;
        }
        let level = |i: usize| {
            let part = &self.blocks[i - 8..i + 8];
            let power = part.iter().map(|w| w.weighted).sum::<f32>() / (16 * HOP) as f32;
            10. * power.max(1e-10).log10()
        };
        let first = level(self.start);
        let last = level(self.start + self.count);
        if first.min(last) < -40. {
            return base;
        }
        // One broad trim for both sources. Bound its slope in both
        // directions and taper at each edge, leaving silence and attacks.
        let mut offsets = vec![0f32; self.count + 1];
        let mut ceiling = vec![0f32; self.count + 1];
        for (i, d) in offsets.iter_mut().enumerate().take(self.count).skip(1) {
            let at = self.start + i;
            let t = i as f32 / self.count as f32;
            let measured = level(at);
            let target = first + (last - first) * smooth(t);
            let error = target - measured;
            if measured < -43. {
                continue;
            }
            let margin = smooth(i.min(self.count - i) as f32 / 14.);
            let peak = self.blocks[at - 2..=at + 2]
                .iter()
                .map(|w| w.peak)
                .fold(1., f32::max);
            let cap = (20. * (29196. / peak).log10()).clamp(0., 3.);
            ceiling[i] = cap;
            *d = (0.90 * error.signum() * (error.abs() - 0.4).max(0.)).clamp(-3., cap) * margin;
        }
        for i in 1..=self.count {
            ceiling[i] = ceiling[i].min(ceiling[i - 1] + 0.2);
            offsets[i] = offsets[i].clamp(offsets[i - 1] - 0.2, offsets[i - 1] + 0.2);
        }
        offsets[self.count] = 0.;
        for i in (0..self.count).rev() {
            ceiling[i] = ceiling[i].min(ceiling[i + 1] + 0.2);
            offsets[i] = offsets[i].clamp(offsets[i + 1] - 0.2, offsets[i + 1] + 0.2);
        }
        let trim = |i: usize| {
            let l = i.saturating_sub(4);
            let r = (i + 5).min(offsets.len());
            let avg = offsets[l..r].iter().sum::<f32>() / (r - l) as f32;
            // Smoothing a gain near a loud hit must never undo the cap.
            (avg * smooth(i.min(self.count - i) as f32 / 10.)).min(ceiling[i])
        };
        let mut gain: Vec<_> = (0..=self.count).map(trim).collect();
        let peak = gain.iter().map(|d| d.abs()).fold(0., f32::max);
        if peak < 0.45 {
            return base;
        }
        for (i, w) in self.blocks[self.start..][..self.count]
            .iter_mut()
            .enumerate()
        {
            let power = 10f32.powf((gain[i] + gain[i + 1]) / 20.);
            w.raw *= power;
            w.weighted *= power;
        }
        let score = self.cost();
        if score + 0.15 >= base {
            return base;
        }
        let n = plan.curve.len() - 1;
        for g in &mut gain {
            *g = 10f32.powf(*g / 20.);
        }
        for (i, row) in plan.curve.iter_mut().enumerate().take(n).skip(1) {
            let t = i as f32 * self.count as f32 / n as f32;
            let k = (t as usize).min(self.count - 1);
            let scale = gain[k] + (gain[k + 1] - gain[k]) * (t - k as f32);
            for v in row {
                *v *= scale;
            }
        }
        plan.info["contour_db"] = peak.into();
        score
    }
}

// Compare what the player would actually render, including its live meters.
// A personal edit gets a little more latitude than an automatic suggestion.
pub(in crate::audio::crossfade) fn prefer_reference(
    local: &Plan,
    other: &mut Plan,
    tail: &[u8],
    head: &[u8],
    levels: &Levels,
    custom: bool,
    sync: bool,
) -> bool {
    if local.info["simple"] == true
        || local.info.get("vocal_after").is_some()
        || local.target() + RATE > tail.len() / FRAME
        || other.target() + RATE / 2 > tail.len() / FRAME
        || (local.info["matched"] == true && other.info["matched"] != true)
        || (sync && !custom && other.info["matched"] != true)
        || other.frames < RATE / 2
    {
        return false;
    }
    let old = Render::new(local, tail, head, levels).changes();
    if other.info.get("vocal_after").is_none() {
        Render::new(other, tail, head, levels).contour_above(other, 1.5);
    }
    let new = Render::new(other, tail, head, levels).changes();
    let margin = if custom { 0.6 } else { 0.35 };
    new.0 <= old.0 + margin && new.1.iter().zip(old.1).all(|(&x, y)| x <= y + 0.75)
}

pub(in crate::audio::crossfade) fn prefer_exit(
    initial: &Plan,
    earlier: &Plan,
    tail: &[u8],
    head: &[u8],
    levels: &Levels,
) -> bool {
    if earlier.info["simple"] == true
        || earlier.leading != initial.leading
        || earlier.frames < 3 * RATE
        || earlier.frames * 4 < 3 * initial.frames
        || earlier.target() < initial.target() + RATE / 2
        || earlier.target() + RATE > tail.len() / FRAME
        || earlier.trailing > initial.trailing + 8 * RATE
        || initial.info["matched"] == true && earlier.info["matched"] != true
    {
        return false;
    }
    let old = Render::new(initial, tail, head, levels).changes();
    let new = Render::new(earlier, tail, head, levels).changes();
    new.0 <= old.0 + 0.45 && new.1.iter().zip(old.1).all(|(&x, y)| x <= y + 0.75)
}

pub(in crate::audio::crossfade) fn prefer_entry(
    initial: &Plan,
    later: &Plan,
    tail: &[u8],
    head: &[u8],
    levels: &Levels,
    unmarked: bool,
) -> bool {
    let old = Render::new(initial, tail, head, levels).changes();
    let new = Render::new(later, tail, head, levels).changes();
    if unmarked {
        return new.0 + 0.9 < old.0 && new.1.iter().zip(old.1).all(|(&x, y)| x <= y);
    }
    // Retain the longer introduction in a tie. A verified rhythmic
    // match can justify a small difference in the level measurement.
    let margin = if later.info["matched"] == true {
        -0.3
    } else {
        0.4
    };
    new.0 + margin < old.0
}

pub(in crate::audio::crossfade) fn refine(
    plan: Plan,
    tail: &[u8],
    head: &[u8],
    max: usize,
    levels: &Levels,
    mut candidate: impl FnMut(usize, Mode) -> Option<Plan>,
) -> Plan {
    // Preserve a detected vocal attack. Skip the extra pass when the
    // standby is late and another render could consume the safety margin.
    if plan.frames < 2 * RATE
        || plan.info.get("vocal_after").is_some()
        || plan.target() + RATE / 2 > tail.len() / FRAME
    {
        return plan;
    }
    let (plan, dips) = select(plan, tail, head, max, levels, &mut candidate);
    if dips {
        rise::extend(plan, tail, head, max, levels, candidate)
    } else {
        plan
    }
}

// When both grids are aligned, try half of an even phrase on the
// *rendered* beat clock. A short or off-grid join has no such candidate.
fn half_phrase(frames: usize, beat: usize) -> Option<usize> {
    if beat == 0 {
        return None;
    }
    let bar = beat * 4;
    let bars = (frames + bar / 2) / bar;
    (bars >= 4 && bars.is_multiple_of(2) && frames.abs_diff(bars * bar) <= beat / 8)
        .then_some(bars / 2 * bar)
}

fn select(
    mut plan: Plan,
    tail: &[u8],
    head: &[u8],
    max: usize,
    levels: &Levels,
    mut candidate: impl FnMut(usize, Mode) -> Option<Plan>,
) -> (Plan, bool) {
    let score = |plan: &mut Plan| {
        let mut render = Render::new(plan, tail, head, levels);
        let dips = render.dips();
        (render.contour(plan), dips)
    };
    let (mut best, mut dips) = score(&mut plan);
    // Keep the measured level correction, but do not move a verified
    // drum handoff into a smoother part where the drums have stopped.
    if plan.info["style"] == "drums" {
        return (plan, false);
    }
    if best < 3.0 {
        // A smooth sum can hide two competing parts. Leave a locked
        // grid alone, otherwise compare a shorter exchange at the same cues.
        if plan.frames > 5 * RATE
            && plan.info["matched"] != true
            && !dips
            && plan.info.get("loop_beats").is_none()
            && plan.target() + 2 * RATE <= tail.len() / FRAME
            && plan.info["volume_mode"] != "carry"
        {
            let limit = (plan.frames * 3 / 5).clamp(7 * RATE / 2, 5 * RATE);
            if let Some(trial) = audition::crowded(&plan, tail, head, levels)
                && let Some(mut shorter) = candidate(limit, Mode::Unmatched)
                && shorter.frames >= 7 * RATE / 2
                && shorter.leading == plan.leading
                && shorter.trailing == plan.trailing
                && shorter.info.get("loop_beats").is_none()
                && trial.prefers_shorter(&mut shorter, tail, head, levels)
            {
                return (shorter, false);
            }
        }
    }
    if !dips
        && let Some(shorter) = audition::unaligned(&plan, tail, head, levels, |cap| {
            candidate(cap, Mode::Unmatched)
        })
    {
        return (shorter, false);
    }
    if best < 3.0 {
        return (plan, dips);
    }
    let initial = plan.frames;
    let sync = plan.info["matched"] == true;
    let beat = plan.info["bpm_in"].as_f64().map_or(0.5, |bpm| 60. / bpm);
    let phrase = (8. * beat).clamp(3.5, 5.25);
    let half = if sync {
        plan.beat_frames.and_then(|b| half_phrase(initial, b))
    } else {
        None
    };
    let mut tried = [0; 3];
    for limit in [
        half,
        Some(initial * 76 / 100),
        Some((phrase * RATE as f64) as usize),
    ]
    .into_iter()
    .flatten()
    {
        if limit + RATE / 6 >= initial
            || limit < 3 * RATE
            || tried.iter().any(|&old| limit.abs_diff(old) < RATE / 4)
        {
            continue;
        }
        tried.rotate_right(1);
        tried[0] = limit;
        let Some(mut other) = candidate(limit, Mode::Smart) else {
            continue;
        };
        if other.frames < 3 * RATE
            || other.frames >= initial
            || (Some(limit) == half && other.frames.abs_diff(limit) > RATE / 12)
            || other.info.get("vocal_after").is_some()
            || other.leading != plan.leading
            || other.trailing != plan.trailing
            || sync && other.info["matched"] != true
        {
            continue;
        }
        let (cost, dip) = score(&mut other);
        let penalty = 0.25 + 0.1 * (initial - other.frames) as f32 / RATE as f32;
        if cost + penalty < best {
            plan = other;
            dips = dip;
            best = cost + penalty;
        }
    }
    // A very short synchronized join can expose the whole difference
    // between a loud part and a quiet one. A longer window can carry a
    // late entrance. A shorter one can get clear of a musical break.
    let longer = (initial + 2 * RATE).clamp(5 * RATE, 10 * RATE).min(max);
    // Keep an aligned phrase unless a different length solves a large
    // problem. Reserve extreme lengths for a particularly difficult
    // join, e.g. a break just before a final quiet phrase.
    for (limit, threshold, extra) in [
        (longer, 3., 0.),
        (7 * RATE / 2, 5., 0.),
        (max, 4.1, 0.45),
        (5 * RATE / 2, 4.2, 0.5),
    ] {
        let penalty = if sync { 1.2 } else { 0.35 } + extra;
        if best < threshold
            || (sync && best < 4.)
            || (limit == max && extra > 0. && limit < longer + RATE)
            || limit > max
            || limit.abs_diff(initial) < RATE / 6
            || limit + plan.trailing + RATE / 2 > tail.len() / FRAME
        {
            continue;
        }
        let Some(mut other) = candidate(limit, Mode::Unmatched) else {
            continue;
        };
        if other.frames < 5 * RATE / 2
            || other.leading > plan.leading
            || other.trailing > plan.trailing
            || other.target() + RATE / 2 > tail.len() / FRAME
        {
            continue;
        }
        let (cost, dip) = score(&mut other);
        if cost + penalty < best {
            for key in ["bpm_in", "bpm_out"] {
                other.info[key] = plan.info[key].take();
            }
            plan = other;
            dips = dip;
            best = cost + penalty;
        }
    }
    (plan, dips)
}

#[test]
fn half_length_requires_a_confirmed_even_phrase() {
    let beat = RATE * 60 / 110;
    assert_eq!(half_phrase(beat * 16 + 12, beat), Some(8 * beat));
    assert_eq!(half_phrase(beat * 12, beat), None);
    assert_eq!(half_phrase(beat * 15, beat), None);
    assert_eq!(half_phrase(beat * 8, beat), None);
    assert_eq!(half_phrase(beat * 16, 0), None);
}
