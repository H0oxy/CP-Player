//! A directed path: a quiet ending can fit a loud opening differently
//! from the same two songs in reverse. Keep the first song as the anchor.
use super::Profile;

const WINDOW: usize = 7;
const TAIL: usize = 24;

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
        let minimum = if from.tail.is_none() {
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
    fn a_fully_tied_window_keeps_original_sparse_indices() {
        let profiles = [song(2, 4); 32];
        let mut order = [0, 3, 8, 10, 11, 12, 14, 15, 17, 18, 19, 20, 25, 30];
        let original = order;
        optimize(&mut order, &profiles);
        assert_eq!(order, original);
    }

    #[test]
    fn a_long_mix_improves_on_greedy_and_keeps_every_recording() {
        // Deterministic profiles with small changes in tempo and occasional
        // key changes from the opening to the ending of a recording.
        let mut seed = 12_345_678u32;
        let mut draw = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((u64::from(seed) * u64::from(n)) >> 32) as u32
        };
        let profiles: Vec<_> = (0..424)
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
                };
                let tail = EdgeProfile {
                    bpm: Some(ending),
                    key: Some(((key + shift) % 12 + 1, mode)),
                    level: levels[1],
                    bass: draw(60) as u8,
                    shape: None,
                };
                Profile {
                    bpm: Some(bpm),
                    key: head.key,
                    intro,
                    outro,
                    head: Some(head),
                    tail: Some(tail),
                }
            })
            .collect();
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
}
