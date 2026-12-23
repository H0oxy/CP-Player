//! A quiet opening can get a gain boost shortly before its first loud
//! beat. Compare a longer handoff over the same opening, including the
//! original gain return. Keep both cue points and favor the beat match.
use super::{FRAME, HOP, Levels, Mode, Plan, RATE, Render, Window};

fn power(part: &[Window]) -> f32 {
    part.iter().map(|w| w.weighted).sum::<f32>() / part.len() as f32
}

impl Render {
    // Use the short projection already made for the contour. Only a
    // real loss of level can justify a longer projection.
    pub(super) fn dips(&self) -> bool {
        let join = self.start + self.count;
        if self.start < 20 || self.count < 20 || self.blocks.len() < join + 10 {
            return false;
        }
        let old = power(&self.blocks[self.start - 20..self.start]);
        let low = power(&self.blocks[join - 10..join + 10]);
        low >= 0.00005 * HOP as f32 && low * 2.5 <= old
    }

    fn rise(&self) -> Option<usize> {
        let join = self.start + self.count;
        if !self.dips() || self.blocks.len() < join + 30 {
            return None;
        }
        let old = power(&self.blocks[self.start - 20..self.start]);
        let low = power(&self.blocks[join - 10..join + 10]);
        let mut best = 2.9;
        let mut rise = None;
        // Look 0.5–3.5 seconds after the proposed handoff. A sustained
        // change needs energy in both halves of the following second.
        for i in join + 10..=(join + 70).min(self.blocks.len() - 20) {
            let after = &self.blocks[i..i + 20];
            let next = power(after);
            if next < old * 0.4
                || next < low * 3.5
                || after
                    .as_chunks::<10>()
                    .0
                    .iter()
                    .any(|p| power(p) < low * 1.6)
            {
                continue;
            }
            let prev = power(&self.blocks[i - 20..i]);
            let attack = power(&after[..8]) / power(&self.blocks[i - 8..i]).max(low);
            let jump = (attack * next / prev.max(low)).sqrt();
            if jump > best {
                best = jump;
                rise = Some((i - self.start) * HOP);
            }
        }
        rise
    }
}

// Carry the ending beneath a quiet entrance. Limit the outgoing
// gain to unity and lower the entrance gain by up to
// 3 dB at the rise. Preserve the EQ ratios and both endpoints.
fn carry(plan: &mut Plan, at: usize) {
    let center = at as f32 / plan.frames as f32;
    let n = (plan.curve.len() - 1) as f32;
    for (i, [a, b, x, y]) in plan.curve.iter_mut().enumerate() {
        let t = i as f32 / n;
        let weight = super::smooth(t / center) * super::smooth((1. - t) / (1. - center));
        let out = 1. + (1. - *a).max(0.) * weight;
        let input = 1. - (1. - std::f32::consts::FRAC_1_SQRT_2) * weight;
        *a *= out;
        *x *= out;
        *b *= input;
        *y *= input;
    }
    plan.info["volume_mode"] = "carry".into();
}

pub(super) fn extend(
    plan: Plan,
    tail: &[u8],
    head: &[u8],
    max: usize,
    levels: &Levels,
    mut candidate: impl FnMut(usize, Mode) -> Option<Plan>,
) -> Plan {
    let sync = plan.info["matched"] == true;
    let boost = plan.info["level_db"].as_f64().unwrap_or_default();
    if plan.frames + 3 * RATE > max
        || (sync && (plan.frames > 4 * RATE || boost < 1.5))
        || plan.info.get("vocal_after").is_some()
        || plan.target() + RATE / 2 > tail.len() / FRAME
    {
        return plan;
    }
    let mut heard = Render::through(&plan, tail, head, levels, max);
    let Some(at) = heard.rise() else {
        return plan;
    };
    let beat = plan.info["bpm_in"].as_f64().map_or(0.5, |bpm| 60. / bpm);
    // A short overlap can finish before the first strong beat. Let a
    // boosted opening develop for up to another bar on a second try.
    let span = |beats: f64| (at + ((beats * beat).clamp(2.5, 4.) * RATE as f64) as usize).min(max);
    let first = span(8.);
    let extra = span(12.);
    let retry = (boost >= 1.5 && extra > first + RATE / 4).then_some(extra);
    for limit in std::iter::once(first).chain(retry) {
        if limit < at + RATE || limit + plan.trailing + RATE / 2 > tail.len() / FRAME {
            continue;
        }
        let Some(mut other) = candidate(limit, Mode::Unmatched) else {
            continue;
        };
        if other.leading != plan.leading
            || other.trailing != plan.trailing
            || other.frames < at + RATE
            || other.target() + RATE / 2 > tail.len() / FRAME
            || other.info.get("vocal_after").is_some()
        {
            continue;
        }
        // Compare the same stretch of incoming music on both paths.
        heard.count = other.frames / HOP;
        let current = heard.cost();
        if sync && current < 6. {
            continue;
        }
        // A second attack can still emerge abruptly from a quiet bed.
        // Only shape the last attempt and never stack two corrections.
        if limit == extra && boost >= 1.5 && current >= 6. && other.recovery == 0 {
            carry(&mut other, at);
        }
        let next = Render::new(&other, tail, head, levels).contour(&mut other);
        let (ceiling, penalty) = if sync { (5., 2.5) } else { (4.5, 1.) };
        if next >= ceiling || next + penalty >= current {
            continue;
        }
        for key in ["bpm_in", "bpm_out"] {
            other.info[key] = plan.info[key].clone();
        }
        return other;
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carry_keeps_the_cues_eq_ratios_and_dry_endpoints() {
        let mut plan = Plan::plain(10 * RATE).unwrap();
        for row in &mut plan.curve {
            row[2] = row[0] * 0.4;
            row[3] = row[1] * 0.6;
        }
        let before = plan.curve.clone();
        carry(&mut plan, 6 * RATE);
        assert_eq!(plan.info["volume_mode"], "carry");
        assert_eq!(plan.curve[0], before[0]);
        assert_eq!(plan.curve.last(), before.last());
        assert!(plan.curve[120][0] > before[120][0]);
        assert!(
            (plan.curve[120][1] / before[120][1] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5
        );
        for ([a, b, x, y], old) in plan.curve.iter().copied().zip(before) {
            assert!((old[0]..=1.).contains(&a));
            assert!((0. ..=old[1]).contains(&b));
            assert!((a * 0.4 - x).abs() < 1e-5 && (b * 0.6 - y).abs() < 1e-5);
        }
    }

    #[test]
    fn only_a_sustained_return_after_a_dip_qualifies() {
        let block = |power| Window {
            weighted: power * HOP as f32,
            ..Default::default()
        };
        let mut render = Render {
            start: 20,
            count: 80,
            blocks: vec![block(0.04); 200],
        };
        assert!(!render.dips());
        render.blocks[75..].fill(block(0.004));
        assert!(render.dips());
        assert_eq!(render.rise(), None);
        render.blocks[144] = block(0.5);
        assert_eq!(render.rise(), None);
        render.blocks[144..].fill(block(0.04));
        assert_eq!(render.rise(), Some(124 * HOP));
        render.blocks.truncate(150);
        assert_eq!(render.rise(), None);
        render.blocks[85..117].fill(block(0.));
        assert!(!render.dips());
    }

    #[test]
    fn longer_blend_keeps_both_cues_and_requires_an_improvement() {
        let signal = |level: i16, seconds| {
            [level, -level, -level, level]
                .map(i16::to_le_bytes)
                .as_flattened()
                .repeat(RATE / 2 * seconds)
        };
        let tail = signal(6500, 15);
        let mut head = signal(1100, 6);
        head.extend(signal(6500, 9));
        let current = || {
            let mut plan = Plan::plain(3 * RATE).unwrap();
            plan.info["bpm_in"] = 120.into();
            plan
        };
        let attempt = |changed: bool, works: bool, boost: Option<f64>| {
            let mut first = current();
            if let Some(db) = boost {
                first.info["bpm_in"] = 160.into();
                first.info["matched"] = true.into();
                first.info["level_db"] = db.into();
            }
            extend(
                first,
                &tail,
                &head,
                12 * RATE,
                &(None, None),
                |limit, mode| {
                    assert!(matches!(mode, Mode::Unmatched));
                    let mut next = Plan::plain(limit).unwrap();
                    if changed {
                        next.leading = RATE / 2;
                    }
                    if works && (boost.is_none() || limit == 10 * RATE) {
                        // Carry the instrumental through the quiet entrance.
                        // Give the incoming attack room before the handoff.
                        let n = next.curve.len() - 1;
                        for (i, row) in next.curve.iter_mut().enumerate() {
                            let t = (i as f32 / n as f32 - 0.5).clamp(0., 0.5) * 2.;
                            row[0] = (1. - t).sqrt();
                            row[1] = t.sqrt();
                        }
                    } else {
                        next.curve
                            .iter_mut()
                            .for_each(|row| *row = [0., 1., 0., 0.]);
                    }
                    Some(next)
                },
            )
        };
        let better = attempt(false, true, None);
        assert!(better.frames > 7 * RATE);
        assert_eq!(better.info["bpm_in"], 120);
        assert_eq!(attempt(true, true, None).frames, 3 * RATE);
        assert_eq!(attempt(false, false, None).frames, 3 * RATE);
        // A short beat match wins unless its boosted intro makes a
        // strong jump. Only the longer retry here can avoid the jump.
        assert_eq!(attempt(false, true, Some(1.)).frames, 3 * RATE);
        assert_eq!(attempt(false, false, Some(3.)).frames, 3 * RATE);
        assert_eq!(attempt(true, true, Some(3.)).frames, 3 * RATE);
        let retry = attempt(false, true, Some(3.));
        assert_eq!(retry.frames, 10 * RATE);
        assert_eq!(retry.info["bpm_in"], 160);
        assert_ne!(retry.info["matched"], true);
    }
}
