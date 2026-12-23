//! A queue-local mix keeps the decision and the graph, never a decoder.
//! Verify PCM again because a stream, seek or standby can decode differently.
use super::{FRAME, Plan, RATE};
use std::hash::{DefaultHasher, Hasher};

pub(crate) struct PreparedPair {
    pub(crate) plan: Plan,
    ends: [u64; 2],
}

fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hash = DefaultHasher::new();
    hash.write(bytes);
    hash.finish()
}

impl PreparedPair {
    pub(crate) fn new(plan: Plan, tail: &[u8], head: &[u8]) -> Option<Self> {
        let ends = Self::check(&plan, tail, head)?;
        Some(Self { plan, ends })
    }

    fn check(plan: &Plan, tail: &[u8], head: &[u8]) -> Option<[u64; 2]> {
        // Include the complete discarded sections and gain recovery.
        let at = tail.len().checked_sub((plan.target() + RATE / 2) * FRAME)?;
        let end = (plan.leading + plan.frames + plan.recovery) * FRAME;
        Some([fingerprint(&tail[at..]), fingerprint(head.get(..end)?)])
    }

    pub(crate) fn for_click(
        &self,
        tail: &[u8],
        head: &[u8],
        duration: f64,
        incoming: f64,
    ) -> Option<Plan> {
        let join = self.plan.info["join"].as_f64()?;
        let length = (duration * RATE as f64).round() as usize;
        if ((duration - join) * RATE as f64).round() as usize != self.plan.target() {
            return None;
        }
        let max = (duration.min(incoming) / 3. * RATE as f64) as usize;
        self.reuse(tail, head, max, length)
    }

    pub(crate) fn reuse(
        &self,
        tail: &[u8],
        head: &[u8],
        max: usize,
        length: usize,
    ) -> Option<Plan> {
        let p = &self.plan;
        if p.frames.max(p.source_frames()) > max
            || p.source_frames() > length.saturating_sub(p.trailing) / 3
            || self.ends != Self::check(p, tail, head)?
        {
            return None;
        }
        Some(p.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shorter_budget_seek_stall_or_changed_samples_reject_the_plan() {
        let mut plan = Plan::plain(RATE).unwrap();
        plan.leading = RATE / 2;
        plan.trailing = RATE;
        plan.recovery = RATE / 4;
        let mut tail = vec![1; 4 * FRAME * RATE];
        let mut head = vec![3; 3 * FRAME * RATE];
        let ready = PreparedPair::new(plan, &tail, &head).unwrap();
        let valid = |a: &[u8], b: &[u8]| ready.reuse(a, b, RATE, 5 * RATE).is_some();
        assert!(valid(&tail[FRAME * RATE..], &head));
        assert!(ready.reuse(&tail, &head, RATE - 1, 5 * RATE).is_none());
        assert!(ready.reuse(&tail, &head, RATE, 3 * RATE).is_none());
        assert!(!valid(&tail[FRAME * RATE * 2..], &head));
        assert!(!valid(&tail, &head[..FRAME * RATE * 3 / 2]));
        head[0] ^= 1;
        assert!(!valid(&tail, &head));
        head[0] ^= 1;
        tail[3 * FRAME * RATE] ^= 1;
        assert!(!valid(&tail, &head));
    }
}
