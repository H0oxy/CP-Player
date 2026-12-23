//! Verify candidate tempos against attacks from this edge. A regular
//! dotted accompaniment alone can mislead full-band autocorrelation.
use super::{EDGE_FRAMES, EdgeProfile, consensus, preview};
use preview::Attacks;

pub(super) struct Evidence {
    near: Attacks,
    broad: Option<Attacks>,
}

impl Evidence {
    fn confirms(&self, bpm: u32) -> bool {
        // A random phase contributes one unit in each of three bins.
        // Match the fourfold threshold in pulse::grid. A wider window
        // may help a weak section, but still needs twice the local floor.
        self.near.supports(bpm, 12.)
            || self
                .broad
                .as_ref()
                .is_some_and(|full| full.supports(bpm, 12.) && self.near.supports(bpm, 6.))
    }
}

pub(super) fn measure(
    bands: [&[f32]; 3],
    tail: bool,
    reference: f32,
) -> (Option<u32>, preview::Shape, Option<Evidence>) {
    let n = bands[0].len();
    let local = bands.map(|band| {
        if tail {
            &band[n.saturating_sub(EDGE_FRAMES)..]
        } else {
            &band[..n.min(EDGE_FRAMES)]
        }
    });
    let (bpm, mut shape, near) = preview::inspect(local, tail, reference);
    // Keep the short-clip path used by playback. In particular, do
    // not ask for seven attacks from a four-beat excerpt.
    if bpm.is_some_and(|b| n < 800 || near.supports(b, 12.)) {
        return (bpm, shape, None);
    }
    let mut evidence = Evidence { near, broad: None };
    if n > EDGE_FRAMES {
        // Widen the observation while keeping the same endpoint. Keep
        // the exchange windows and confidence from the chosen grid together.
        let (candidate, extended, broad) = preview::inspect(bands, tail, reference);
        evidence.broad = Some(broad);
        if bpm.is_some_and(|b| evidence.confirms(b)) {
            return (bpm, shape, None);
        }
        if candidate.is_some_and(|b| evidence.confirms(b)) {
            return (candidate, extended, None);
        }
    }
    shape.steady = false;
    (None, shape, Some(evidence))
}

type Edge = (EdgeProfile, Option<Evidence>);

pub(super) fn resolve(
    mut votes: Vec<u32>,
    head: Option<Edge>,
    tail: Option<Edge>,
) -> (Option<u32>, Option<EdgeProfile>, Option<EdgeProfile>) {
    let edges = [head.as_ref(), tail.as_ref()];
    let local = edges.map(|edge| edge.and_then(|(profile, _)| profile.bpm));
    let supported = |b| {
        edges
            .into_iter()
            .flatten()
            .any(|(_, e)| e.as_ref().is_some_and(|e| e.confirms(b)))
    };
    // Multiple windows can all hear the same offbeat. Count their
    // votes only within a pulse family supported at an actual edge.
    votes.retain(|&b| {
        local
            .into_iter()
            .flatten()
            .any(|p| preview::drift(p, b) <= 0.035)
            || supported(b)
    });
    votes.extend(local.into_iter().flatten());
    // An isolated weak candidate can describe a fill at just one end.
    let tempo = consensus(&mut votes).filter(|&b| {
        votes.len() > 1
            || supported(b)
            || edges
                .into_iter()
                .flatten()
                .any(|(e, _)| e.shape.is_some_and(|s| s.steady))
    });
    let finish = |(mut profile, evidence): Edge| {
        // Confirmation by this edge is required even if the opposite
        // side has a clear pulse. No local hits means no sync claim.
        if let Some(e) = evidence {
            profile.bpm = tempo.filter(|&b| e.confirms(b));
        }
        profile
    };
    (tempo, head.map(finish), tail.map(finish))
}
