//! A directed path: a quiet ending can fit a loud opening differently
//! from the same two songs in reverse. Keep the first song as the anchor.
use super::Profile;

const WINDOW: usize = 7;
const TAIL: usize = 24;
const BREAKS: usize = 64;
// Bound the extra full routes independently of the swap search.
const ROUTE_LIMIT: usize = 64;

pub(super) fn optimize(order: &mut [usize], profiles: &[Profile]) {
    if order.len() < 3 {
        return;
    }
    let mut previous = order.to_vec();
    let fixed = greedy(order, profiles);
    improve(order, profiles, fixed);
    // A saved mix can already have good transitions far apart in the
    // greedy route. Improve its own neighborhoods too, and keep the
    // cheaper complete route. Ties leave the saved sequence intact.
    if order != previous {
        improve(&mut previous, profiles, fixed);
        if cost(&previous, profiles) <= cost(order, profiles) {
            order.copy_from_slice(&previous);
        }
    }
    revise_joins(order, profiles, fixed);
    tempo_routes(order, profiles, fixed);
    // On long routes fewer than half the joins can enter one boundary
    // search. Give the newly exposed neighborhoods one more pass.
    if order.len() > 2 * BREAKS {
        improve(order, profiles, fixed);
        revise_joins(order, profiles, fixed);
    }
    // Try exchanging complete, distant runs after the original route has
    // converged. The interior of each run, including its direction, is fixed.
    for _ in 0..8 {
        if !trade_runs(order, profiles, fixed) {
            break;
        }
    }
}

fn revise_joins(order: &mut [usize], profiles: &[Profile], fixed: usize) {
    exchange(order, profiles, fixed);
    if reconnect(order, profiles, fixed) {
        // Revisit local choices at the newly adjacent boundaries.
        improve(order, profiles, fixed);
    }
}

// Compare both directions around one octave at the end of the fixed
// opening. Seed from track tempo, then score actual outgoing/incoming
// edges. Keep equal profiles in their current relative order.
fn tempo_routes(order: &mut [usize], profiles: &[Profile], fixed: usize) {
    if order.len() <= fixed + WINDOW || order.len() > ROUTE_LIMIT {
        return;
    }
    let folded = |id: usize| {
        let p = profiles[id];
        let bpm = p.bpm.or_else(|| p.head?.bpm).or_else(|| p.tail?.bpm)?;
        // A left shift to the top bit maps b, 2b and 4b to one key.
        bpm.checked_shl(bpm.leading_zeros())
    };
    let Some(anchor) = order[fixed - 1..].iter().find_map(|&id| folded(id)) else {
        return;
    };
    let mut best = cost(order, profiles);
    for up in [true, false] {
        let mut trial = order.to_vec();
        trial[fixed..].sort_by_key(|&id| {
            folded(id).map_or(u32::MAX, |t| {
                if up {
                    t.wrapping_sub(anchor)
                } else {
                    anchor.wrapping_sub(t)
                }
            })
        });
        improve(&mut trial, profiles, fixed);
        revise_joins(&mut trial, profiles, fixed);
        let score = cost(&trial, profiles);
        if score < best {
            // Take the first remaining copy of each requested profile.
            for i in fixed..order.len() {
                let j = (i..order.len())
                    .find(|&j| profiles[order[j]] == profiles[trial[i]])
                    .unwrap();
                order[i..=j].rotate_right(1);
            }
            best = score;
        }
    }
}

// Two remote songs may each belong in the other's slot. Moving either
// alone can make both neighborhoods worse. Check the four directed
// joins together, preserving the anchor and the order on equal costs.
fn exchange(order: &mut [usize], profiles: &[Profile], fixed: usize) {
    let at = |order: &[usize], slot: usize, id: usize| {
        let before = f64::from(profiles[order[slot - 1]].penalty(profiles[id]));
        let after = order
            .get(slot + 1)
            .map_or(0., |&j| f64::from(profiles[id].penalty(profiles[j])));
        before + after
    };
    let mut gaps: Vec<_> = (fixed..order.len())
        .map(|i| (i, at(order, i, order[i])))
        .collect();
    let rank = |x: &(usize, f64), y: &(usize, f64)| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0));
    if gaps.len() > TAIL {
        gaps.select_nth_unstable_by(TAIL, rank);
        gaps.truncate(TAIL);
    }
    gaps.sort_unstable_by(rank);
    for (i, _) in gaps {
        let old = at(order, i, order[i]);
        let mut gain = 0.;
        let mut best = i;
        for j in fixed..order.len() {
            // Adjacent slots share a join. Window refinement handles them.
            if i.abs_diff(j) < 2 || profiles[order[i]] == profiles[order[j]] {
                continue;
            }
            let saving =
                old + at(order, j, order[j]) - at(order, i, order[j]) - at(order, j, order[i]);
            if saving > gain {
                gain = saving;
                best = j;
            }
        }
        order.swap(i, best);
    }
}

// Evaluate directed connections between the weakest joins. The last
// column represents the end of the playlist and has no successor cost.
type Links = [[f64; BREAKS + 1]; BREAKS + 1];

fn boundaries(order: &[usize], profiles: &[Profile], fixed: usize) -> (Vec<usize>, Links) {
    let mut gaps: Vec<_> = (fixed..order.len())
        .map(|i| (i, profiles[order[i - 1]].penalty(profiles[order[i]])))
        .collect();
    if gaps.len() > BREAKS {
        gaps.select_nth_unstable_by(BREAKS, |a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        gaps.truncate(BREAKS);
    }
    let mut cuts: Vec<_> = gaps.into_iter().map(|g| g.0).collect();
    cuts.sort_unstable();
    cuts.push(order.len());
    let mut edges = [[0.; BREAKS + 1]; BREAKS + 1];
    for (i, &from) in cuts.iter().enumerate() {
        let song = profiles[order[from - 1]];
        for (j, &to) in cuts[..cuts.len() - 1].iter().enumerate() {
            edges[i][j] = f64::from(song.penalty(profiles[order[to]]));
        }
    }
    (cuts, edges)
}

// Swap [a,b) and [c,d) without reversing the intervening tracks.
// For fixed b,c the gains from crossing a,c and b,d are independent.
// Grow the best left prefix and right suffix to check all four cuts in
// quadratic time. Neither exchange may introduce a worse peak mismatch.
fn trade_runs(order: &mut [usize], profiles: &[Profile], fixed: usize) -> bool {
    if order.len() <= fixed + WINDOW {
        return false;
    }
    let (cuts, edges) = boundaries(order, profiles, fixed);
    // A lower harmonic cost alone cannot justify a new six-decibel step
    // across the two measured edges.
    let jump = |from: usize, to: usize| {
        let out = profiles[order[cuts[from] - 1]].tail;
        let input = order.get(cuts[to]).and_then(|&id| profiles[id].head);
        usize::from(
            out.zip(input)
                .is_some_and(|(x, y)| x.level.abs_diff(y.level) >= 6),
        )
    };
    let gain = |i: usize, j: usize| {
        let old = [edges[i][i], edges[j][j]];
        let new = [edges[i][j], edges[j][i]];
        if new[0].max(new[1]) > old[0].max(old[1])
            || jump(i, j) + jump(j, i) > jump(i, i) + jump(j, j)
        {
            return f64::NEG_INFINITY;
        }
        old[0] + old[1] - new[0] - new[1]
    };
    let n = cuts.len();
    let mut left = [(f64::NEG_INFINITY, 0); BREAKS + 1];
    let mut best = 0.;
    let mut swap = None;
    for b in 1..n - 2 {
        let mut right = (f64::NEG_INFINITY, 0);
        for c in (b + 1..n - 1).rev() {
            let first = gain(b - 1, c);
            if first > left[c].0 {
                left[c] = (first, b - 1);
            }
            let last = gain(b, c + 1);
            if last > right.0 {
                right = (last, c + 1);
            }
            let saving = left[c].0 + right.0;
            if saving > best {
                best = saving;
                swap = Some([cuts[left[c].1], cuts[b], cuts[c], cuts[right.1]]);
            }
        }
    }
    let Some([a, b, c, d]) = swap else {
        return false;
    };
    order[a..d].rotate_right(d - c);
    order[a + d - c..d].rotate_left(b - a);
    true
}

fn reconnect(order: &mut [usize], profiles: &[Profile], fixed: usize) -> bool {
    for pass in 0..TAIL {
        let (gaps, edges) = boundaries(order, profiles, fixed);
        let mut saving = 0.;
        let mut best = None;
        for a in 0..gaps.len() {
            for b in a + 1..gaps.len() {
                for c in b + 1..gaps.len() {
                    let old = edges[a][a] + edges[b][b] + edges[c][c];
                    let new = edges[a][b] + edges[c][a] + edges[b][c];
                    if old - new > saving {
                        saving = old - new;
                        best = Some((gaps[a], gaps[b], gaps[c]));
                    }
                }
            }
        }
        let Some((a, b, c)) = best else {
            return pass > 0;
        };
        order[a..c].rotate_left(b - a);
    }
    true
}

fn cost(order: &[usize], profiles: &[Profile]) -> f64 {
    order
        .windows(2)
        .map(|w| f64::from(profiles[w[0]].penalty(profiles[w[1]])))
        .sum()
}

fn improve(order: &mut [usize], profiles: &[Profile], fixed: usize) {
    if order.len() <= fixed + 1 {
        return;
    }
    // Greedy selection can strand a song at the end, far from its best
    // neighbors. Try every earlier gap for the last few songs first.
    for at in (fixed + 1).max(order.len().saturating_sub(TAIL))..order.len() {
        reinsert(order, profiles, fixed, at);
    }
    // Overlap windows so a previous boundary can change. Each pass
    // includes both outside connections, so the total cannot increase.
    let mut start = fixed;
    loop {
        let end = (start + WINDOW).min(order.len());
        refine(order, profiles, start, end);
        if end == order.len() {
            break;
        }
        start = (start + WINDOW / 2).min(order.len() - WINDOW);
    }
    // A hard change in the middle may be many windows from a better fit.
    // Bound the extra full-list searches even when most cues are uncertain.
    let mut gaps: Vec<_> = (fixed + 1..order.len())
        .filter_map(|i| {
            let penalty = profiles[order[i - 1]].penalty(profiles[order[i]]);
            (penalty > 3.).then_some((i, penalty))
        })
        .collect();
    gaps.sort_by(|a, b| b.1.total_cmp(&a.1));
    gaps.truncate(TAIL);
    // Moving a song earlier leaves subsequent indices intact.
    gaps.sort_by_key(|g| g.0);
    for (at, _) in gaps {
        reinsert(order, profiles, fixed, at);
    }
}

fn greedy(order: &mut [usize], profiles: &[Profile]) -> usize {
    let mut fixed = 1;
    for at in 1..order.len() {
        let from = profiles[order[at - 1]];
        // Legacy rows have fixed penalties for missing measurements.
        // For separate edge measurements only zero is a safe lower bound.
        let minimum = if from.tail.is_none() && from.head.is_none() {
            from.penalty(Profile {
                intro: from.outro,
                ..from
            })
        } else {
            0.
        };
        let mut best = at;
        let mut score = f32::INFINITY;
        for (i, &id) in order.iter().enumerate().skip(at) {
            let penalty = from.penalty(profiles[id]);
            if penalty < score {
                best = i;
                score = penalty;
                if score == minimum {
                    break;
                }
            }
        }
        // Keep an exact match or a closely compatible opening pair.
        if at == 1 && (score == minimum || score <= 0.5) {
            fixed = 2;
        }
        order[at..=best].rotate_right(1);
    }
    fixed
}

fn reinsert(order: &mut [usize], profiles: &[Profile], fixed: usize, at: usize) {
    let song = profiles[order[at]];
    let extra = |before: Profile, after: Option<Profile>| {
        f64::from(before.penalty(song))
            + after.map_or(0., |next| {
                f64::from(song.penalty(next)) - f64::from(before.penalty(next))
            })
    };
    let mut cost = extra(
        profiles[order[at - 1]],
        order.get(at + 1).map(|&i| profiles[i]),
    );
    let mut best = at;
    for slot in (fixed..at).rev() {
        let next = profiles[order[slot]];
        if song == next {
            break; // Do not jump ahead of an equivalent song.
        }
        let candidate = extra(profiles[order[slot - 1]], Some(next));
        if candidate < cost {
            best = slot;
            cost = candidate;
        }
    }
    order[best..=at].rotate_right(1);
}

fn members(mut mask: usize) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let index = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        Some(index)
    })
}

fn refine(order: &mut [usize], profiles: &[Profile], start: usize, end: usize) {
    let n = end - start;
    let mut ids = [0; WINDOW];
    ids[..n].copy_from_slice(&order[start..end]);
    let mut edge = [[0.; WINDOW]; WINDOW];
    // cost[mask][i] is the cheapest way from song i through all remaining
    // songs in mask to the fixed song just outside the window (if any).
    let mut cost = [[0.; WINDOW]; 1 << WINDOW];
    for i in 0..n {
        let song = profiles[ids[i]];
        if let Some(&next) = order.get(end) {
            cost[0][i] = f64::from(song.penalty(profiles[next]));
        }
        for j in 0..n {
            edge[i][j] = f64::from(song.penalty(profiles[ids[j]]));
        }
    }
    let mut remaining = (1 << n) - 1;
    for mask in 1..remaining {
        for i in members(remaining ^ mask) {
            cost[mask][i] = members(mask)
                .map(|j| edge[i][j] + cost[mask ^ (1 << j)][j])
                .fold(f64::INFINITY, f64::min);
        }
    }
    // Enumerate in current playlist order to keep ties stable.
    let mut previous = order[start - 1];
    for slot in &mut order[start..end] {
        let total = |j: usize| {
            f64::from(profiles[previous].penalty(profiles[ids[j]])) + cost[remaining ^ (1 << j)][j]
        };
        let best = members(remaining)
            .min_by(|&a, &b| total(a).total_cmp(&total(b)))
            .unwrap();
        *slot = ids[best];
        previous = *slot;
        remaining ^= 1 << best;
    }
}

#[cfg(test)]
mod tests {
    use super::super::EdgeProfile;
    use super::*;

    fn song(intro: u16, outro: u16) -> Profile {
        Profile {
            bpm: Some(120),
            key: Some((8, 'A')),
            intro: Some(intro),
            outro: Some(outro),
            ..Profile::default()
        }
    }

    fn total(order: &[usize], profiles: &[Profile]) -> f32 {
        order
            .windows(2)
            .map(|w| profiles[w[0]].penalty(profiles[w[1]]))
            .sum()
    }

    #[test]
    fn matching_the_energy_exchange_breaks_a_tie_on_tempo_key_and_average_level() {
        use crate::audio::crossfade::preview;
        // All three summaries are identical. The first song drops at
        // the swap, so only the active entrance will fill that gap.
        let edge = |tail: bool, quiet: bool| {
            let levels: Vec<_> = (0..560)
                .map(|i| {
                    let part = if tail { i >= 360 } else { i < 200 };
                    let gain = if part && quiet { 0.25 } else { 1. };
                    gain * if i % 50 == 10 { 10000. } else { 1200. }
                })
                .collect();
            let (bpm, shape) = preview::measure(&levels, &[0.; 560], &[0.; 560], tail, 10000.);
            assert_eq!(bpm, Some(120));
            EdgeProfile {
                bpm,
                key: Some((8, 'A')),
                level: 8,
                bass: 45,
                shape: Some(shape),
                spectrum: None,
            }
        };
        let mut profiles = [song(0, 0); 3];
        profiles[0].tail = Some(edge(true, true));
        profiles[1].head = Some(edge(false, true));
        profiles[2].head = Some(edge(false, false));
        let mut order = [0, 1, 2];
        optimize(&mut order, &profiles);
        assert_eq!(order, [0, 2, 1]);
    }

    #[test]
    fn a_better_saved_route_can_outweigh_an_exact_opening_match() {
        let profiles = [song(0, 0), song(1, 0), song(0, 90)];
        let mut order = [0, 1, 2];
        let mut baseline = order;
        greedy(&mut baseline, &profiles);
        assert_eq!(baseline, [0, 2, 1]);
        optimize(&mut order, &profiles);
        assert_eq!(order, [0, 1, 2]);
    }

    #[test]
    fn a_slightly_worse_entrance_avoids_a_large_jump_later() {
        let profiles = [
            song(0, 0),
            song(0, 0),
            song(0, 90),
            song(1, 10),
            song(10, 0),
        ];
        let mut order = [0, 1, 2, 3, 4];
        let mut baseline = order;
        greedy(&mut baseline, &profiles);
        optimize(&mut order, &profiles);
        assert_eq!(order, [0, 1, 3, 4, 2]);
        assert!(total(&order, &profiles) < total(&baseline, &profiles) * 0.1);
    }

    #[test]
    fn the_last_song_can_move_to_the_beginning_across_many_windows() {
        let mut profiles = vec![song(0, 0), song(0, 0)];
        profiles.extend((0..24).map(|i| song(4 * i, 4 * i + 4)));
        profiles.push(song(1, 0));
        let mut order: Vec<_> = (0..profiles.len()).collect();
        optimize(&mut order, &profiles);
        assert!(order.into_iter().eq([0, 1, 26].into_iter().chain(2..26)));
    }

    #[test]
    fn distant_runs_trade_places_without_reversing_the_directed_joins() {
        let mut profiles = vec![song(0, 0), song(0, 0)];
        let runs = (10..28).chain(0..10).chain(28..36);
        profiles.extend(runs.map(|i| song(i, i + 1)));
        let mut order: Vec<_> = (0..profiles.len()).collect();
        assert!(reconnect(&mut order, &profiles, 2));
        assert_eq!(total(&order, &profiles), 0.);
        let expected = (0..2).chain(20..30).chain(2..20).chain(30..38);
        assert!(order.into_iter().eq(expected));
    }

    #[test]
    fn four_seams_repair_two_distant_runs_without_changing_their_interiors() {
        let profiles: Vec<_> = (0..23).map(|i| song(i, i + 1)).collect();
        let mut order: Vec<_> = (0..3)
            .chain(14..20)
            .chain(6..14)
            .chain(3..6)
            .chain(20..23)
            .collect();
        assert!(trade_runs(&mut order, &profiles, 2));
        assert!(order.iter().copied().eq(0..23));
        assert!(!trade_runs(&mut order, &profiles, 2));
    }

    #[test]
    fn exchange_repairs_two_remote_slots_without_touching_the_opening() {
        let profiles: Vec<_> = (0..32).map(|i| song(i, i + 1)).collect();
        let mut order: Vec<_> = (0..profiles.len()).collect();
        order.swap(5, 24);
        exchange(&mut order, &profiles, 2);
        assert!(order.iter().copied().eq(0..32));
    }

    #[test]
    fn a_fully_tied_window_keeps_original_sparse_indices() {
        let profiles = [song(2, 4); 32];
        let mut order = [0, 3, 8, 10, 11, 12, 14, 15, 17, 18, 19, 20, 25, 30];
        let original = order;
        optimize(&mut order, &profiles);
        assert_eq!(order, original);
    }

    #[test]
    fn octave_routes_preserve_the_fixed_prefix_and_equal_recordings() {
        let mut profiles = synthetic_profiles(12_345_678);
        profiles[2] = profiles[0];
        profiles[8] = profiles[12];
        profiles[28] = profiles[12];
        let mut order: Vec<_> = (0..60).step_by(2).collect();
        order[2..].reverse();
        let before = order.clone();
        tempo_routes(&mut order, &profiles, 2);
        assert!(cost(&order, &profiles) < cost(&before, &profiles));
        assert_eq!(&order[..2], &before[..2]);
        assert!(
            order
                .iter()
                .copied()
                .filter(|id| [8, 12, 28].contains(id))
                .eq([28, 12, 8])
        );
        order.sort_unstable();
        assert!(order.into_iter().eq((0..60).step_by(2)));
    }

    #[test]
    fn extra_tempo_routes_skip_long_lists_and_unmeasured_tempos() {
        let profiles = synthetic_profiles(12_345_678);
        let mut order: Vec<_> = (0..=ROUTE_LIMIT).collect();
        let original = order.clone();
        tempo_routes(&mut order, &profiles, 1);
        assert_eq!(order, original);
        let mut unmeasured = profiles;
        for p in &mut unmeasured {
            p.bpm = None;
            p.head.as_mut().unwrap().bpm = None;
            p.tail.as_mut().unwrap().bpm = None;
        }
        tempo_routes(&mut order[..ROUTE_LIMIT], &unmeasured, 1);
        assert_eq!(order, original);
    }

    fn synthetic_profiles(mut seed: u32) -> Vec<Profile> {
        // Deterministic profiles with small changes in tempo and occasional
        // key changes from the opening to the ending of a recording.
        let mut draw = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((u64::from(seed) * u64::from(n)) >> 32) as u32
        };
        (0..424)
            .map(|_| {
                let bpm = 85 + draw(75);
                let key = draw(12) as u8;
                let mode = if draw(2) == 0 { 'A' } else { 'B' };
                let opening = bpm + draw(3) - 1;
                let ending = bpm + draw(3) - 1;
                let shift = match draw(8) {
                    0 => 11,
                    1 => 1,
                    _ => 0,
                };
                let intro = Some(draw(30) as u16);
                let outro = Some(draw(30) as u16);
                let levels = [draw(10) as u8, draw(10) as u8];
                let head = EdgeProfile {
                    bpm: Some(opening),
                    key: Some((key + 1, mode)),
                    level: levels[0],
                    bass: draw(60) as u8,
                    shape: None,
                    spectrum: None,
                };
                let tail = EdgeProfile {
                    bpm: Some(ending),
                    key: Some(((key + shift) % 12 + 1, mode)),
                    level: levels[1],
                    bass: draw(60) as u8,
                    shape: None,
                    spectrum: None,
                };
                Profile {
                    bpm: Some(bpm),
                    key: head.key,
                    intro,
                    outro,
                    head: Some(head),
                    tail: Some(tail),
                    ..Profile::default()
                }
            })
            .collect()
    }

    #[test]
    fn a_long_mix_improves_on_greedy_and_keeps_every_recording() {
        let profiles = synthetic_profiles(12_345_678);
        let mut order: Vec<_> = (0..profiles.len()).collect();
        let mut baseline = order.clone();
        greedy(&mut baseline, &profiles);
        optimize(&mut order, &profiles);
        let before = total(&baseline, &profiles);
        let after = total(&order, &profiles);
        eprintln!("424 synthetic tracks, greedy cost {before:.2}, refined cost {after:.2}");
        assert!(after < before);
        assert_eq!(order[0], 0);
        order.sort_unstable();
        assert!(order.into_iter().eq(0..profiles.len()));
    }

    #[test]
    fn old_profiles_have_fewer_large_jumps_across_long_mixes() {
        // Measure the joins themselves, independent of the scoring weights.
        let (mut tempo, mut keys, mut levels) = (0, 0, 0);
        for seed in 12_345_678..12_345_690 {
            let profiles = synthetic_profiles(seed);
            let mut order: Vec<_> = (0..profiles.len()).collect();
            optimize(&mut order, &profiles);
            for pair in order.windows(2) {
                let a = profiles[pair[0]].tail.unwrap();
                let b = profiles[pair[1]].head.unwrap();
                let left = f64::from(a.bpm.unwrap());
                let right = f64::from(b.bpm.unwrap());
                let (lo, hi) = (left.min(right), left.max(right));
                let drift = (hi - lo).min((hi * 0.5 - lo).abs()) / lo;
                tempo += i32::from(drift > 0.08);
                let (x, m) = a.key.unwrap();
                let (y, n) = b.key.unwrap();
                let d = x.abs_diff(y);
                keys += i32::from(d.min(12 - d) + u8::from(m != n) > 1);
                levels += i32::from(a.level.abs_diff(b.level) >= 6);
            }
        }
        eprintln!("5,076 joins: {tempo} beyond 8%, {keys} far keys, {levels} at least 6 dB");
        // Version 1 of the playlist ordering on these same profiles.
        assert!(tempo < 42 && keys < 211 && levels < 290);
    }
}
