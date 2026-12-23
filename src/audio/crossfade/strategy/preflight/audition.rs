//! Compare the actual contribution of each song after EQ and effects.
//! A level meter on the sum cannot see two equally loud parts trade
//! places abruptly. Keep timing fixed throughout these trials.
use super::super::{Energy, measure::Bands, volume::power};
use super::{FRAME, HOP, Levels, Plan, RATE, Render, smooth};
use crate::audio::crossfade::blend::{Filter, Sweep};

mod center;
#[cfg(test)]
mod tests;
mod tone;

#[derive(Default)]
struct Stems {
    bands: [Bands; 2],
    energy: [Energy; 2],
    blocks: Vec<[Energy; 2]>,
    frames: usize,
    peak: f32,
}

impl Stems {
    fn push(&mut self, a: [f32; 2], b: [f32; 2]) {
        self.bands[0].accumulate(a, &mut self.energy[0]);
        self.bands[1].accumulate(b, &mut self.energy[1]);
        for ch in 0..2 {
            self.peak = self.peak.max((a[ch] + b[ch]).abs());
        }
        self.frames += 1;
        if self.frames == HOP {
            self.blocks
                .push(std::mem::take(&mut self.energy).map(|v| v.mean(HOP)));
            self.frames = 0;
        }
    }

    fn local(&self, i: usize) -> [Energy; 2] {
        let w = &self.blocks[i.saturating_sub(4)..(i + 5).min(self.blocks.len())];
        [0, 1].map(|side| Energy::mean_blocks(w.iter().map(|p| p[side])))
    }
}

pub(super) struct Trial {
    stems: Stems,
    cost: f32,
    steps: [f32; 2],
    jump: f32,
    collision: f32,
    score: f32,
}

impl Trial {
    fn measure(plan: &Plan, tail: &[u8], head: &[u8], levels: &Levels) -> Self {
        let mut stems = Stems::default();
        let mix = Render::inspect(plan, tail, head, levels, plan.frames, |a, b| {
            stems.push(a, b)
        });
        let (cost, steps) = mix.changes();
        let n = stems.blocks.len();
        let mut share = Vec::with_capacity(n);
        let mut collision = 0.;
        let mut reversal = 0.;
        let mut jump = 0f32;
        for i in 0..n {
            let [a, b] = stems.local(i);
            let sum = power(a) + power(b);
            let previous = share.last().copied().unwrap_or(0.);
            // Ignore rests. Ducking both parts should never improve a score.
            let fraction = if sum > 100. * 100. {
                power(b) / sum
            } else {
                previous
            };
            share.push(fraction);
            if i >= 8 {
                jump = jump.max((fraction - share[i - 8]).abs());
            }
            reversal += (previous - fraction).max(0.);
            if a.foreground() && b.foreground() {
                collision += a.mid.min(b.mid) / (a.mid + b.mid);
            }
        }
        collision /= n as f32;
        let score = cost + 3. * jump + 1.5 * reversal + 4. * collision;
        Self {
            stems,
            cost,
            steps,
            jump,
            collision,
            score,
        }
    }

    fn preserves_levels(&self, base: &Self) -> bool {
        self.cost <= base.cost + 0.1
            && self
                .steps
                .iter()
                .zip(base.steps)
                .all(|(&x, y)| x <= y + 0.1)
            && self.jump <= base.jump + 0.035
            && self.collision <= base.collision + 0.012
            && self.stems.peak <= base.stems.peak.max(31000.)
    }

    fn improves(&self, base: &Self) -> bool {
        self.preserves_levels(base) && self.score + 0.18 < base.score
    }

    // Aim for a gradual transfer of listening-band energy. Preserve the
    // local power sum when possible, without chasing individual notes.
    fn balance(&self, plan: &mut Plan, conserve: bool) -> bool {
        let n = self.stems.blocks.len();
        let mut db = vec![[0f32; 2]; n + 1];
        for (i, row) in db.iter_mut().enumerate().take(n).skip(1) {
            let [a, b] = self.stems.local(i).map(power);
            if a.min(b) < 70. * 70. {
                continue;
            }
            let t = i as f32 / n as f32;
            let share = smooth(t);
            let weight = smooth(i.min(n - i) as f32 / 12.);
            let boost = if self.stems.peak < 26000. { 2. } else { 0. };
            for (v, ratio) in row
                .iter_mut()
                .zip([(1. - share) * (a + b) / a, share * (a + b) / b])
            {
                // Correct 70% of the power mismatch in decibels.
                *v = weight * (7. * ratio.log10()).clamp(-5., boost);
            }
        }
        let peak = self.apply_balance(plan, db, conserve);
        plan.info["balance_db"] = peak.into();
        peak >= 0.6
    }

    fn apply_balance(&self, plan: &mut Plan, mut db: Vec<[f32; 2]>, conserve: bool) -> f32 {
        let n = self.stems.blocks.len();
        // Limit both slopes to 4 dB/s, then smooth the corners.
        let limit = |last: [f32; 2], pair: &mut [f32; 2]| {
            for (v, p) in pair.iter_mut().zip(last) {
                *v = v.clamp(p - 0.2, p + 0.2);
            }
            *pair
        };
        db[1..n].iter_mut().fold([0.; 2], limit);
        db[1..n].iter_mut().rev().fold([0.; 2], limit);
        let count = plan.curve.len() - 1;
        let mut peak = 0f32;
        for (i, row) in plan.curve.iter_mut().enumerate().take(count).skip(1) {
            let pos = i as f32 * n as f32 / count as f32;
            let k = (pos as usize).min(n - 1);
            let mut offsets = [0.; 2];
            for (s, value) in offsets.iter_mut().enumerate() {
                let mean = |at: usize| {
                    let range = &db[at.saturating_sub(4)..(at + 5).min(n + 1)];
                    range.iter().map(|v| v[s]).sum::<f32>() / range.len() as f32
                        * smooth(at.min(n - at) as f32 / 8.)
                };
                *value = mean(k) + (mean(k + 1) - mean(k)) * pos.fract();
            }
            if conserve {
                // Recheck local power after limiting the individual ramps.
                // With a flat sum, even a small new dip can spoil the swap.
                let left = self.stems.local(k).map(power);
                let right = self.stems.local((k + 1).min(n - 1)).map(power);
                let [a, b] = [0, 1].map(|s| left[s] + (right[s] - left[s]) * pos.fract());
                offsets = redistribute(a, b, offsets);
            }
            for (s, delta) in offsets.into_iter().enumerate() {
                peak = peak.max(delta.abs());
                let gain = 10f32.powf(delta / 20.);
                row[s] *= gain;
                row[s + 2] *= gain;
            }
        }
        peak
    }
}

fn redistribute(a: f32, b: f32, offsets: [f32; 2]) -> [f32; 2] {
    if a.min(b) <= 1. {
        return [0.; 2];
    }
    let [x, y] = offsets.map(|v| 10f32.powf(v / 10.));
    let norm = (a + b) / (a * x + b * y);
    // Transfer the same amount of power in opposite directions.
    // Both gains must remain inside the original -5 to +2 dB limits.
    let cut = 1. - 10f32.powf(-5. / 10.);
    let boost = 10f32.powf(2. / 10.) - 1.;
    let shift = (a * (norm * x - 1.)).clamp(-(cut * a).min(boost * b), (boost * a).min(cut * b));
    [
        10. * (1. + shift / a).log10(),
        10. * (1. - shift / b).log10(),
    ]
}

// Only move a repeated pickup when the new downbeat also works in
// the rendered mix. Include gain recovery, foreground overlap and peaks.
pub(in crate::audio::crossfade) fn prefer_pickup(
    local: &Plan,
    later: &mut Plan,
    tail: &[u8],
    head: &[u8],
    levels: &Levels,
) -> bool {
    Render::new(later, tail, head, levels).contour(later);
    let old = Trial::measure(local, tail, head, levels);
    let mut new = Trial::measure(later, tail, head, levels);
    // When the pickup gives way to a louder section, test keeping
    // the bass out until the incoming backing can support it.
    if (new.jump > old.jump + 0.12 || new.cost > old.cost + 0.35)
        && later.processing.treble.is_none()
        && later.processing.effect.is_none()
    {
        let mut trial = later.clone();
        let k = trial.curve.len() - 1;
        trial.sweep = Some(Sweep::new(Filter::HighBoth, 0.5, k + 1));
        trial.info["filter_mode"] = Filter::HighBoth.name().into();
        new.balance(&mut trial, false);
        Render::new(&trial, tail, head, levels).contour_above(&mut trial, 1.4);
        let check = Trial::measure(&trial, tail, head, levels);
        if check.score < new.score {
            new = check;
            *later = trial;
        }
    }
    let margin = if local.info["matched"] == true {
        0.35
    } else {
        0.65
    };
    // A musical change can have a sharper drum transient even when
    // the sustained step is lower. Only trade it for less masking.
    let saved = (masking(&old.stems) - masking(&new.stems)).clamp(0., 2.);
    new.stems.peak <= old.stems.peak.max(31000.)
        && new.collision <= old.collision + 0.02
        && new.steps[0] <= old.steps[0] + 0.65 + 0.45 * saved
        && new.steps[1] <= old.steps[1] + 0.65
        && new.score <= old.score + margin + 0.75 * saved
}

pub(in crate::audio::crossfade) fn audition(
    plan: &mut Plan,
    tail: &[u8],
    head: &[u8],
    levels: &Levels,
) {
    if plan.frames < 5 * RATE / 2
        || plan.target() + 2 * RATE > tail.len() / FRAME
        || plan.info["simple"] == true
        || plan.info.get("vocal_after").is_some()
        || matches!(plan.info["volume_mode"].as_str(), Some("lead" | "carry"))
        || plan.info.get("loop_beats").is_some()
    {
        return;
    }
    let locked = matches!(plan.info["volume_mode"].as_str(), Some("drums" | "phrase"));
    if locked && plan.frames < 4 * RATE && plan.center_beat.is_none() {
        return;
    }
    let measure = |p: &Plan| Trial::measure(p, tail, head, levels);
    let base = measure(plan);
    if locked || (base.jump < 0.3 && base.collision < 0.04 && base.cost < 2.5) {
        if !center::select(plan, &base, tail, head, levels) {
            tone::match_edges(plan, &base, tail, head, levels);
        }
        return;
    }
    let mut best = base.score;
    let mut winner = None;
    let mut consider = |p: Plan| {
        let trial = measure(&p);
        if trial.improves(&base) && trial.score < best {
            best = trial.score;
            winner = Some((p, trial));
        }
    };
    let mut balanced = plan.clone();
    let changed = base.balance(&mut balanced, false);
    if changed {
        consider(balanced.clone());
        if base.stems.peak < 26000. {
            let mut steady = plan.clone();
            if base.balance(&mut steady, true) {
                consider(steady);
            }
        }
    }
    if plan.processing.effect.is_some() || plan.sweep.is_some() {
        let mut dry = plan.clone();
        dry.processing.effect = None;
        dry.sweep = None;
        for key in ["effect", "filter_mode"] {
            dry.info.as_object_mut().unwrap().remove(key);
        }
        consider(dry);
    }
    if plan.processing.treble.is_none() {
        let middle = base.stems.blocks.len() / 2;
        let [a, b] = base.stems.local(middle);
        let filter = match (a.brightness() > 0.08, b.brightness() > 0.08) {
            (true, true) => Filter::LowBoth,
            (true, false) => Filter::HighInLowOut,
            (false, true) => Filter::LowInHighOut,
            _ => Filter::HighBoth,
        };
        for filter in [filter, Filter::LowInHighOut] {
            if plan.info["filter_mode"] == filter.name() {
                continue;
            }
            let mut filtered = if changed {
                balanced.clone()
            } else {
                plan.clone()
            };
            filtered.info["filter_mode"] = filter.name().into();
            filtered.sweep = Some(Sweep::new(filter, 0.5, filtered.curve.len()));
            consider(filtered);
            if filter == Filter::LowInHighOut {
                break;
            }
        }
    }
    let current = if let Some((selected, trial)) = winner {
        *plan = selected;
        trial
    } else {
        base
    };
    if !center::select(plan, &current, tail, head, levels) {
        tone::match_edges(plan, &current, tail, head, levels);
    }
    if plan.frames >= 4 * RATE && current.jump < 0.43 && masking(&current.stems) > 0.6 {
        let final_mix = measure(plan);
        separate(plan, &final_mix, tail, head, levels);
    }
}

// A wide pad or doubled voice can occupy the same band as the lead
// without sitting in the stereo centre. Count seconds of competing
// midrange at comparable levels, separately from the joint loudness.
fn masking(stems: &Stems) -> f32 {
    let mut total = 0.;
    for i in 0..stems.blocks.len() {
        let [a, b] = stems.local(i);
        if a.mid.min(b.mid) < 250. * 250.
            || a.mid < 0.18 * a.power()
            || b.mid < 0.18 * b.power()
            || !(a.foreground()
                || b.foreground()
                || (a.mid > 0.42 * a.power() && b.mid > 0.42 * b.power()))
        {
            continue;
        }
        total += a.mid.min(b.mid) / a.mid.max(b.mid);
    }
    total * HOP as f32 / RATE as f32
}

fn separate(plan: &mut Plan, base: &Trial, tail: &[u8], head: &[u8], levels: &Levels) {
    let risk = masking(&base.stems);
    // A brief shared note is harmless. Avoid undoing a gain ramp
    // which already rescued an abrupt handoff.
    if risk < 0.8 || plan.frames < 4 * RATE || plan.processing.effect.is_some() {
        return;
    }
    let mut other = plan.clone();
    let blocks = base.stems.blocks.len();
    let hit = plan.center_beat.map_or(0.5, |p| p.0);
    // Keep both rhythms, but bring only one part to the foreground
    // on either side of the swap. Preserve the observed power sum.
    let db = (0..=blocks)
        .map(|i| {
            let t = i as f32 / blocks as f32;
            let delta =
                4. * (2. * smooth(0.5 + (t - hit) / 0.38) - 1.) * smooth(t.min(1. - t) / 0.24);
            [-delta, delta]
        })
        .collect();
    let peak = base.apply_balance(&mut other, db, true);
    let trial = Trial::measure(&other, tail, head, levels);
    let next = masking(&trial.stems);
    if next < risk * 0.8
        && trial.cost <= base.cost + 0.22
        && trial
            .steps
            .iter()
            .zip(base.steps)
            .all(|(&x, y)| x <= y + 0.45)
        && trial.jump <= (base.jump + 0.18).min(0.43)
        && trial.stems.peak <= base.stems.peak.max(31000.)
    {
        other.info["separation_db"] = peak.into();
        *plan = other;
    }
}

pub(super) fn crowded(plan: &Plan, tail: &[u8], head: &[u8], levels: &Levels) -> Option<Trial> {
    let trial = Trial::measure(plan, tail, head, levels);
    (masking(&trial.stems) > 0.8).then_some(trial)
}

impl Trial {
    pub(super) fn prefers_shorter(
        &self,
        other: &mut Plan,
        tail: &[u8],
        head: &[u8],
        levels: &Levels,
    ) -> bool {
        Render::new(other, tail, head, levels).contour_above(other, 1.5);
        let next = Trial::measure(other, tail, head, levels);
        let saved = masking(&self.stems) - masking(&next.stems);
        saved > 0.38
            && next.score < self.score + saved.min(1.) * 0.65
            && next.stems.peak <= self.stems.peak.max(31000.)
            && next
                .steps
                .iter()
                .zip(self.steps)
                .all(|(&x, y)| x <= y + 0.45)
            && next.jump <= self.jump + 0.15
    }
}
