//! Mono s16 at 8 kHz, sampled only at the two ends of the track.
use crate::{
    audio::crossfade::{bpm, tempo_distance},
    i18n::text,
};
use serde_json::{Value, json};
use std::f64::consts::TAU;

mod ordering;

const RATE: usize = 8000;
const FRAME: usize = RATE / 100;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Smart,
    Bpm,
    Key,
    Intro,
    Outro,
}

impl Mode {
    pub(super) fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "" | "smart" => Self::Smart,
            "bpm" => Self::Bpm,
            "key" => Self::Key,
            "intro" => Self::Intro,
            "outro" => Self::Outro,
            _ => return None,
        })
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Smart => text("Микс", "Mix"),
            Self::Bpm => "BPM",
            Self::Key => "Camelot",
            Self::Intro => text("Вступление", "Intro"),
            Self::Outro => text("Концовка", "Outro"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Profile {
    pub bpm: Option<u32>,
    pub key: Option<(u8, char)>,
    // Tenths of a second of low-energy material on each edge.
    pub intro: Option<u16>,
    pub outro: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) head: Option<EdgeProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tail: Option<EdgeProfile>,
}

// Keep edge measurements in the private index. Playlists only carry the
// original, portable summary. Levels are relative to the track, not its gain.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct EdgeProfile {
    bpm: Option<u32>,
    key: Option<(u8, char)>,
    level: u8,
    bass: u8,
}

impl Profile {
    // Older Luma mixes already store the measurements. Validate the
    // annotations before using them in Camelot arithmetic or scoring.
    pub(super) fn stored(row: &Value) -> Option<Self> {
        let edge = |field: &str| {
            row[field]
                .as_f64()
                .filter(|v| (0.0..=24.).contains(v))
                .map(|v| (v * 10.).round() as u16)
        };
        let intro = edge("mix_intro");
        let outro = edge("mix_outro");
        if intro.is_none() && outro.is_none() {
            return None;
        }
        let key = row["mix_key"].as_str().and_then(|s| {
            let mode = s.chars().last()?;
            let number = s.strip_suffix(mode)?.parse::<u8>().ok()?;
            ((1..=12).contains(&number) && matches!(mode, 'A' | 'B')).then_some((number, mode))
        });
        let bpm = row["mix_bpm"]
            .as_u64()
            .filter(|n| (1..=400).contains(n))
            .map(|n| n as u32);
        if (row.get("mix_key").is_some() && key.is_none())
            || (row.get("mix_bpm").is_some() && bpm.is_none())
        {
            return None;
        }
        Some(Self {
            bpm,
            key,
            intro,
            outro,
            ..Self::default()
        })
    }

    pub fn valid(self) -> bool {
        self.intro.is_some() || self.outro.is_some()
    }

    pub(super) fn detailed(self) -> bool {
        self.head.is_some() && self.tail.is_some()
    }

    pub(super) fn valid_values(self) -> bool {
        let valid = |bpm: Option<u32>, key: Option<(u8, char)>| {
            bpm.is_none_or(|v| (1..=400).contains(&v))
                && key.is_none_or(|(n, m)| (1..=12).contains(&n) && matches!(m, 'A' | 'B'))
        };
        self.valid()
            && valid(self.bpm, self.key)
            && self.intro.is_none_or(|v| v <= 240)
            && self.outro.is_none_or(|v| v <= 240)
            && [self.head, self.tail]
                .into_iter()
                .flatten()
                .all(|edge| valid(edge.bpm, edge.key) && edge.level <= 40 && edge.bass <= 100)
    }

    pub fn useful(self, mode: Mode) -> bool {
        match mode {
            Mode::Smart => {
                self.bpm.is_some()
                    || self.key.is_some()
                    || self.intro.unwrap_or(0) > 0
                    || self.outro.unwrap_or(0) > 0
            }
            Mode::Bpm => self.bpm.is_some(),
            Mode::Key => self.key.is_some(),
            Mode::Intro => self.intro.is_some(),
            Mode::Outro => self.outro.is_some(),
        }
    }

    fn annotate(self, mut track: Value) -> Value {
        if let Some(fields) = track.as_object_mut() {
            for (field, value) in [
                ("mix_bpm", self.bpm.map(|v| json!(v))),
                (
                    "mix_key",
                    self.key.map(|(n, mode)| json!(format!("{n}{mode}"))),
                ),
                ("mix_intro", self.intro.map(|v| json!(v as f64 / 10.))),
                ("mix_outro", self.outro.map(|v| json!(v as f64 / 10.))),
            ] {
                if let Some(v) = value {
                    fields.insert(field.into(), v);
                } else {
                    fields.remove(field);
                }
            }
        }
        track
    }

    fn penalty(self, next: Self) -> f32 {
        // Support half/double time. Relative major/minor and adjacent
        // fifths are closer than more distant keys on the Camelot wheel.
        let pair = self.tail.zip(next.head);
        let tempo = self
            .tail
            .and_then(|e| e.bpm)
            .or(self.bpm)
            .zip(next.head.and_then(|e| e.bpm).or(next.bpm));
        let tempo = tempo.map_or(2., |(a, b)| {
            let drift = tempo_distance(f64::from(a), f64::from(b)) as f32;
            // The player can sustain a blend at small offsets. Beyond
            // four percent even a short overlap can produce double kicks.
            16. * drift + ((drift - 0.02) * 32.).clamp(0., 1.25)
        });
        let keys = self
            .tail
            .and_then(|e| e.key)
            .or(self.key)
            .zip(next.head.and_then(|e| e.key).or(next.key));
        let harmony = keys.map_or(1.8, |((a, am), (b, bm))| {
            let distance = a.abs_diff(b);
            let steps = distance.min(12 - distance);
            match (steps, am == bm) {
                (0, true) => 0.,
                (0, false) => 0.3,
                (1, true) => 0.4,
                _ => 1.4 + steps as f32 * 0.4,
            }
        });
        let edges = self
            .outro
            .zip(next.intro)
            .map_or(0.7, |(a, b)| f32::from(a.abs_diff(b).min(100)) / 50.);
        let texture = pair.map_or(edges, |(a, b)| {
            // Intro/outro lengths matter less once we know the sound at
            // the actual join. A 10 dB step costs about one Camelot detour.
            edges * 0.25
                + a.level.abs_diff(b.level) as f32 * 0.14
                + a.bass.abs_diff(b.bass) as f32 * 0.012
        });
        tempo + harmony + texture
    }
}

pub(super) fn arrange(tracks: &[Value], profiles: &[Profile], mode: Mode) -> Option<Vec<Value>> {
    let (mut order, unknown): (Vec<_>, Vec<_>) =
        (0..profiles.len()).partition(|&i| profiles[i].useful(mode));
    if order.len() < 2 {
        return None;
    }
    match mode {
        Mode::Bpm => order.sort_by_key(|&i| profiles[i].bpm),
        Mode::Key => order.sort_by_key(|&i| profiles[i].key),
        Mode::Intro => order.sort_by_key(|&i| profiles[i].intro),
        Mode::Outro => order.sort_by_key(|&i| profiles[i].outro),
        Mode::Smart => ordering::optimize(&mut order, profiles),
    }
    Some(
        order
            .into_iter()
            .chain(unknown)
            .map(|i| profiles[i].annotate(tracks[i].clone()))
            .collect(),
    )
}

fn levels(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<{ FRAME * 2 }>()
        .0
        .iter()
        .map(|part| {
            let power = part
                .as_chunks::<2>()
                .0
                .iter()
                .map(|s| f32::from(i16::from_le_bytes([s[0], s[1]])).powi(2))
                .sum::<f32>();
            (power / FRAME as f32).sqrt()
        })
        .collect()
}

fn edge(rms: &[f32], tail: bool) -> Option<u16> {
    let levels: Vec<_> = rms
        .as_chunks::<10>()
        .0
        .iter()
        .map(|frame| frame.iter().sum::<f32>() / 10.)
        .collect();
    if levels.len() < 10 {
        return None;
    }
    let mut ranked = levels.clone();
    let at = ranked.len() * 9 / 10;
    let reference = *ranked.select_nth_unstable_by(at, f32::total_cmp).1;
    if reference < 20. {
        return None;
    }
    let loud = |v: &f32| *v >= 0.45 * reference;
    let ticks = if tail {
        levels.iter().rev().position(loud)
    } else {
        levels.iter().position(loud)
    };
    ticks.map(|n| n as u16)
}

// Reuse each half-second Goertzel calculation for the whole track and
// the corresponding edge. Never decode or transform the same audio twice.
#[derive(Default)]
struct Chroma {
    all: [f64; 12],
    head: [f64; 12],
    tail: [f64; 12],
}

fn chroma(bytes: &[u8], totals: &mut Chroma, start: Option<usize>, end: Option<usize>) {
    const N: usize = RATE / 2;
    let coefficients: [f64; 48] = std::array::from_fn(|i| {
        let hz = 440. * 2f64.powf((i as f64 - 33.) / 12.);
        2. * (TAU * hz / RATE as f64).cos()
    });
    let gain: Vec<_> = (0..N)
        .map(|i| 0.5 - 0.5 * (TAU * i as f64 / N as f64).cos())
        .collect();
    let mut window = vec![0.; N];
    for (n, chunk) in bytes.as_chunks::<{ N * 2 }>().0.iter().enumerate() {
        let center = n * 50 + 25;
        let opening = start.is_some_and(|s| (s..s + 1000).contains(&center));
        let closing = end.is_some_and(|e| (e.saturating_sub(1000)..e).contains(&center));
        for ((item, s), w) in window.iter_mut().zip(chunk.as_chunks::<2>().0).zip(&gain) {
            *item = f64::from(i16::from_le_bytes([s[0], s[1]])) * w;
        }
        for (index, k) in coefficients.iter().enumerate() {
            let (mut a, mut b) = (0., 0.);
            for &x in &window {
                (a, b) = (x + k * a - b, a);
            }
            let power = a * a + b * b - k * a * b;
            // Integrate power to favor sustained notes over the dispersed
            // sidebands of strong rhythmic attacks.
            let power = power.max(0.);
            totals.all[index % 12] += power;
            if opening {
                totals.head[index % 12] += power;
            }
            if closing {
                totals.tail[index % 12] += power;
            }
        }
    }
}

fn key(pitches: [f64; 12]) -> Option<(u8, char)> {
    // Pearson correlation with the Krumhansl–Kessler pitch profiles.
    const MAJOR: [f64; 12] = [
        6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
    ];
    const MINOR: [f64; 12] = [
        6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
    ];
    let peak = pitches.iter().copied().fold(0., f64::max);
    if pitches.iter().filter(|&&n| n > peak * 0.1).count() < 3 {
        return None;
    }
    let normalize = |x: [f64; 12]| {
        let mean = x.iter().sum::<f64>() / 12.;
        let centered = x.map(|n| n - mean);
        let norm = centered
            .iter()
            .map(|n| n * n)
            .sum::<f64>()
            .sqrt()
            .max(f64::EPSILON);
        centered.map(|n| n / norm)
    };
    let notes = normalize(pitches);
    let mut best = (0., None);
    let mut runner_up = 0.;
    for (profile, offset, letter) in [(MAJOR, 7, 'B'), (MINOR, 4, 'A')] {
        let weights = normalize(profile);
        for root in 0..12 {
            let score = weights
                .iter()
                .enumerate()
                .map(|(i, w)| w * notes[(i + root) % 12])
                .sum::<f64>();
            if score > best.0 {
                runner_up = best.0;
                let number = (root * 7 + offset) % 12 + 1;
                best = (score, Some((number as u8, letter)));
            } else if score > runner_up {
                runner_up = score;
            }
        }
    }
    if best.0 > 0.48 && best.0 - runner_up > 0.035 {
        best.1
    } else {
        None
    }
}

fn describe(
    bytes: &[u8],
    levels: &[f32],
    reference: f32,
    notes: [f64; 12],
    tail: bool,
) -> EdgeProfile {
    // Measure rhythmic support over ten seconds and energy over the five
    // nearest the handoff. A low-pass envelope can expose a kick pattern
    // hidden in a loud sustained vocal or guitar.
    let mut low = 0f32;
    let bass: Vec<_> = bytes
        .as_chunks::<{ FRAME * 2 }>()
        .0
        .iter()
        .map(|block| {
            let mut power = 0.;
            for &sample in block.as_chunks::<2>().0 {
                low += 0.111 * (i16::from_le_bytes(sample) as f32 - low);
                power += low * low;
            }
            (power / FRAME as f32).sqrt()
        })
        .collect();
    let rms = |v: &[f32]| {
        let n = v.len().min(500);
        let slice = if tail { &v[v.len() - n..] } else { &v[..n] };
        (slice.iter().map(|x| x * x).sum::<f32>() / n.max(1) as f32).sqrt()
    };
    let volume = rms(levels).max(1.);
    EdgeProfile {
        bpm: bpm(levels).or_else(|| bpm(&bass)),
        key: key(notes),
        level: (20. * (reference / volume).log10()).round().clamp(0., 40.) as u8,
        bass: (100. * rms(&bass) / volume).round().min(100.) as u8,
    }
}

pub(super) fn measure(first: &[u8], last: Option<&[u8]>, complete: bool) -> Profile {
    let head = levels(first);
    let tail = last.map(levels);
    let intro = edge(&head[..head.len().min(2400)], false);
    let outro = if complete {
        edge(&head[head.len().saturating_sub(2400)..], true)
    } else {
        tail.as_deref().and_then(|levels| edge(levels, true))
    };
    if intro.is_none() && outro.is_none() {
        return Profile::default();
    }
    let mut votes: Vec<_> = head
        .chunks(1000)
        .chain(tail.as_deref().unwrap_or_default().chunks(1000))
        .filter_map(bpm)
        .collect();
    votes.sort_unstable();
    let tempo = votes.get(votes.len() / 2).copied();
    let mut pitches = Chroma::default();
    let closing = tail.as_deref().unwrap_or(&head);
    let start = intro.map(|v| usize::from(v) * 10);
    let end = outro.map(|v| closing.len().saturating_sub(usize::from(v) * 10));
    chroma(
        first,
        &mut pitches,
        start,
        if complete { end } else { None },
    );
    if let Some(bytes) = last {
        chroma(bytes, &mut pitches, None, end);
    }
    let reference = head.iter().chain(closing).copied().fold(1., f32::max);
    let head = start.map(|start| {
        let stop = head.len().min(start + 1000);
        describe(
            &first[start * FRAME * 2..stop * FRAME * 2],
            &head[start..stop],
            reference,
            pitches.head,
            false,
        )
    });
    let tail = end.map(|end| {
        let start = end.saturating_sub(1000);
        describe(
            &last.unwrap_or(first)[start * FRAME * 2..end * FRAME * 2],
            &closing[start..end],
            reference,
            pitches.tail,
            true,
        )
    });
    Profile {
        bpm: tempo
            .or_else(|| head.and_then(|e| e.bpm))
            .or_else(|| tail.and_then(|e| e.bpm)),
        key: key(pitches.all),
        intro,
        outro,
        head,
        tail,
    }
}
