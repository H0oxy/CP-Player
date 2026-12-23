//! A repeated instrumental beat can carry a short shared dip. Never
//! invent material, extend a track, or replace a new entrance.
use super::{FRAME, Passage, Plan, RATE, STEP, smooth};

fn repeats(a: &[u8], b: &[u8]) -> bool {
    // Demand the same time-varying accents in two adjacent phrases.
    let mut x = 0.;
    let mut y = 0.;
    let mut xx = 0.;
    let mut yy = 0.;
    let mut xy = 0.;
    let size = RATE / 100 * FRAME;
    let n = (a.len() / size) as f32;
    let energy = |pcm: &[u8]| {
        let sum = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .step_by(5)
            .map(|&v| f32::from(i16::from_le_bytes(v)).powi(2))
            .sum::<f32>();
        sum.sqrt()
    };
    for (l, r) in a.chunks_exact(size).zip(b.chunks_exact(size)) {
        let left = energy(l);
        let right = energy(r);
        x += left;
        y += right;
        xx += left * left;
        yy += right * right;
        xy += left * right;
    }
    let vx = n * xx - x * x;
    let vy = n * yy - y * y;
    x.min(y) > 0.78 * x.max(y)
        && vx > 0.04 * x * x
        && vy > 0.04 * y * y
        && n * xy - x * y > 0.76 * (vx * vy).sqrt()
}

fn hole(a: &Passage, b: &Passage) -> Option<(usize, usize)> {
    let gate = a.first.power().min(b.last.power()) * 0.095;
    if gate < 120. * 120. {
        return None;
    }
    let mut start = 0;
    let mut best = (0, 0);
    for (i, (left, right)) in a.blocks.iter().zip(&b.blocks).enumerate() {
        if left.power() + right.power() >= gate {
            if start >= 5 && i - start > best.1 {
                best = (start, i - start);
            }
            start = i + 1;
        }
    }
    // Require a return, so we never repeat the last beat into an
    // intentional pause at the very end of a song.
    (best.1 >= 6).then_some((best.0 * STEP, best.1 * STEP))
}

pub(super) fn fill(plan: &mut Plan, tail: &[u8], a: &Passage, b: &Passage) -> Option<()> {
    let beat = plan.beat_frames?;
    if plan.retimed.is_some()
        || a.foreground > 0.25
        || b.foreground > 0.4
        || !(RATE / 4..=RATE).contains(&beat)
    {
        return None;
    }
    let (at, duration) = hole(a, b)?;
    let (beats, period) = [1, 2, 4, 8, 16]
        .into_iter()
        .map(|n| (n, n * beat))
        .min_by_key(|(_, p)| p.abs_diff(duration))?;
    let length = period.min(duration);
    if duration.abs_diff(period) > period / 4 || at + length > plan.frames {
        return None;
    }
    let start = tail.len() - plan.target() * FRAME;
    let cut = start + at * FRAME;
    let span = period * FRAME;
    let prior = &tail[cut.checked_sub(span * 2)?..cut];
    let (left, right) = prior.split_at(span);
    if !repeats(left, right) || Passage::new(right).foreground > 0.20 {
        return None;
    }
    let mut mixed = tail[start..start + plan.frames * FRAME].to_vec();
    let fade = (RATE / 10).min(length / 4);
    for (i, (dry, copy)) in mixed[at * FRAME..]
        .as_chunks_mut::<FRAME>()
        .0
        .iter_mut()
        .zip(right.as_chunks::<FRAME>().0)
        .take(length)
        .enumerate()
    {
        let strength = 0.65 * smooth(i.min(length - 1 - i) as f32 / fade as f32);
        for (x, y) in dry
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(copy.as_chunks::<2>().0)
        {
            let from = f32::from(i16::from_le_bytes(*x));
            let to = f32::from(i16::from_le_bytes(*y));
            *x = ((from + strength * (to - from)).round() as i16).to_le_bytes();
        }
    }
    plan.retimed = Some((plan.frames, mixed.into()));
    plan.info["loop_beats"] = beats.into();
    Some(())
}
