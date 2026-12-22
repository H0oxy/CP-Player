//! Pick a beat where one part makes room for the next. Keep the existing
//! accent matcher for steady material that needs no tempo correction.
use super::super::blend::{Blend, Style};
use super::{Edge, HOP, RATE, Rhythm, accent_error, rms};

mod cues;

pub(super) struct Join {
    // Additional 10 ms blocks beyond the initial silence/fade trims.
    pub cut: usize,
    pub skip: usize,
    pub frames: usize,
    pub source: usize,
    pub blend: Option<Blend>,
}

impl Rhythm {
    // A long run of periodic hits is stronger evidence than the four
    // attacks needed to show a tentative BPM in the UI.
    fn steady(&self) -> bool {
        let span = (self.hits.last().unwrap() - self.hits[0]) as f64 / self.beat;
        self.hits.len() >= 6 && (self.hits.len() - 1) as f64 >= 0.72 * span
    }
}

struct Section {
    level: f32,
    sustained: f32,
    upper: f32,
}

impl Edge<'_> {
    fn section(&self, range: std::ops::Range<usize>) -> Section {
        let level = rms(&self.levels[range.clone()]);
        // A single accented kick must not be mistaken for a whole
        // section getting louder. Compress peaks before averaging.
        let mean = |sum: f32| (sum / range.len() as f32).powi(2);
        let sustained = mean(self.levels[range.clone()].iter().map(|x| x.sqrt()).sum());
        let upper = mean(
            range
                .clone()
                .map(|i| {
                    (self.levels[i].powi(2) - self.bass[i].powi(2))
                        .max(0.)
                        .sqrt()
                        .sqrt()
                })
                .sum(),
        );
        Section {
            level,
            sustained,
            upper,
        }
    }
}

fn balance(a: f32, b: f32) -> f32 {
    a.min(b) / a.max(b).max(1.)
}

pub(super) fn choose(
    old: &Edge<'_>,
    new: &Edge<'_>,
    a: Option<&Rhythm>,
    b: &Rhythm,
    max: usize,
) -> Option<Join> {
    if max < 2 * RATE || !b.steady() {
        return None;
    }
    let tail = old.levels.len();
    let mut anchors = Vec::new();
    let mut speed = 1.;
    if let Some(a) = a {
        // Do not infer time stretching from half/double tempo or a sparse
        // pattern. The ordinary alignment path still handles those cases.
        let ratio = a.beat / b.beat;
        if !a.steady() || ratio.max(1. / ratio) > 1.08 {
            return None;
        }
        if (ratio - 1.).abs() > 0.009 && (ratio - 1.).abs() * max as f64 > RATE as f64 * 0.035 {
            speed = ratio;
        }
        anchors.extend(a.hits.iter().copied());
        // A release can hide exactly the kick that marks the transition.
        // Bridge one missing hit between two measured neighbors.
        for pair in a.hits.windows(2) {
            if ((pair[1] - pair[0]) as f64 - 2. * a.beat).abs() <= 2. {
                anchors.push((pair[0] + pair[1]).div_ceil(2));
            }
        }
        // A break can omit the downbeat itself. Project at most one beat.
        anchors.push(a.hits.last().unwrap() + a.beat.round() as usize);
    } else {
        // A dying note can have no beat. Test its release against the
        // incoming grid, without claiming both tempos were synchronized.
        anchors.extend((tail.saturating_sub(max / HOP)..tail).step_by(4));
    }

    let beat = b.beat * HOP as f64;
    let period = a.map_or(b.beat, |a| a.beat);
    let mut best = f32::INFINITY;
    let mut selected = None;
    for &y in &b.hits {
        let intro = y * HOP;
        if intro < RATE / 2 || intro > max * 2 / 3 {
            continue;
        }
        for &x in &anchors {
            if x >= tail || x == 0 {
                continue;
            }
            let outro = (tail - x) * HOP;
            let source = (outro as f64 + intro as f64 * speed).round() as usize;
            let frames = (source as f64 / speed).round() as usize;
            if frames.max(source) > max
                || frames.min(source) < 2 * RATE
                || source > old.pcm.len()
                || frames > new.pcm.len()
                || intro < frames / 3
                || intro > frames * 2 / 3
            {
                continue;
            }
            let beats = frames as f64 / beat;
            if beats < 4.5 {
                continue;
            }
            let span = ((beats * 0.5).floor() as usize).min(3);
            let before = ((span as f64 * period).round() as usize).min((source - outro) / HOP);
            let after = before.min(tail - x);
            let next = ((span as f64 * b.beat).round() as usize)
                .min(y)
                .min(frames / HOP - y);
            let left = old.section(x - before..x);
            let right = old.section(x..x + after);
            let start = new.section(y - next..y);
            let body = new.section(y..y + next);
            if left.level < 80. || body.level < 80. {
                continue;
            }
            let drop = right.sustained / left.sustained.max(1.);
            let darkens = right.upper / left.upper.max(1.);
            let rise = start.sustained / body.sustained.max(1.);
            let style = if drop < 0.4 && left.level < body.level * 0.8 && rise > 0.6 {
                Some(Style::Highpass)
            } else if rise < 0.48 && drop < 0.9 {
                Some(Style::Lowpass)
            } else if drop < 0.6 || (darkens < 0.5 && drop < 0.95) {
                Some(Style::Build)
            } else {
                None
            };
            // Without a pulse on the old side, demand a sustained release
            // and continuous incoming audio before opening the filters.
            if a.is_none()
                && (drop > 0.34 || rise < 0.6 || rms(&old.levels[x..]) > 0.4 * left.level)
            {
                continue;
            }
            if style.is_none() && speed == 1. {
                continue;
            }
            let mut mismatch = 0.;
            if let Some(a) = a {
                if b.hits.partition_point(|&at| at * HOP < frames) < 4 {
                    continue;
                }
                let Some(error) = accent_error(
                    a,
                    b,
                    x,
                    y,
                    tail - source / HOP..tail,
                    0..frames.div_ceil(HOP),
                ) else {
                    continue;
                };
                mismatch = error;
            }
            let center = intro as f32 / frames as f32;
            // Prefer a two-bar exchange for short breaks, with room for
            // four bars of buildup when both the music and limit allow it.
            let goal = if matches!(style, Some(Style::Build))
                && max as f64 >= 15. * beat
                && (tail - x) as f64 >= 6. * period
            {
                16.
            } else {
                8.
            };
            // A level change also reduces the normalized accent strength
            // of every subsequent kick. Do not lose a whole beat to that.
            let score = (beats as f32 - goal).abs() * 0.22
                + (center - 0.5).abs() * 4.
                + mismatch * if style.is_some() { 0.6 } else { 2. }
                + if style.is_some() {
                    drop.min(rise).min(darkens)
                } else {
                    1.35
                };
            if score < best {
                best = score;
                let blend = style.map(|style| Blend {
                    style,
                    center,
                    width: 0.32 / beats as f32,
                    balance: [
                        balance(left.level, start.level),
                        balance(right.level, body.level),
                    ],
                });
                selected = Some((
                    Join {
                        cut: 0,
                        skip: 0,
                        frames,
                        source,
                        blend,
                    },
                    x,
                    y,
                ));
            }
        }
    }
    // Keep an existing phrase boundary at the natural edges. Only
    // spend more of either song when those edges have no clear handoff.
    if let Some(a) = a
        && !selected
            .as_ref()
            .is_some_and(|(join, _, _)| join.blend.is_some())
        && let Some(join) = cues::choose(old, new, a, b, max)
    {
        return Some(join);
    }
    let (mut join, x, y) = selected?;
    if a.is_some()
        && let (Some(left), Some(right)) = (old.attack(x), new.attack(y))
    {
        let source = join.source + (right as f64 * speed).round() as usize - left;
        let frames = (source as f64 / speed).round() as usize;
        if frames.max(source) <= max
            && frames.min(source) >= 2 * RATE
            && source <= old.pcm.len()
            && frames <= new.pcm.len()
        {
            join.source = source;
            join.frames = frames;
        }
    }
    Some(join)
}
