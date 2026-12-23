//! Render a playlist transition without opening a device or moving the queue.
//! Both sources are interleaved stereo s16le at the device rate.
use super::{
    Buffers, CueHints, FRAME, HEAD_SECONDS, LiveGain, MAX_SECONDS, Plan, RATE, TAIL_SECONDS,
    head_bytes,
};
use crate::audio::normalize::Level;
use serde_json::{Value, json};

pub(crate) fn render_preview(
    tail: &[u8],
    head: &[u8],
    duration: f64,
    mut hints: CueHints,
    live: [Option<&LiveGain>; 2],
) -> Option<Plan> {
    if !duration.is_finite()
        || duration <= 0.
        || !hints.incoming_seconds.is_finite()
        || hints.incoming_seconds <= 0.
        || [tail, head]
            .iter()
            .any(|pcm| pcm.len() < RATE / 2 * FRAME || !pcm.len().is_multiple_of(FRAME))
    {
        return None;
    }
    for cue in [&mut hints.intro, &mut hints.outro] {
        if !(0.15..=24.).contains(cue) {
            *cue = 0.;
        }
    }

    // Only the player's normal lookahead participates in planning. A few
    // extra seconds on either side provide context for the listener.
    let budget = duration.min(hints.incoming_seconds) / 3.;
    if budget < 0.4 {
        return None;
    }
    let limit = budget.min(f64::from(MAX_SECONDS));
    hints.reference = hints.reference.filter(|r| r.compatible(duration));
    let reserve = TAIL_SECONDS
        .max(hints.outro + limit + 6.)
        .max(hints.reference.map_or(0., |r| r.reserve()));
    let tail_bytes = ((reserve + 1.) * RATE as f64) as usize * FRAME;
    let lookahead = budget
        .min(HEAD_SECONDS)
        .max(hints.reference.map_or(0., |r| r.head()))
        .max((hints.intro + limit).min(hints.incoming_seconds - 1.25));
    let length = ((duration * RATE as f64).round() as usize).max(tail.len() / FRAME);
    let (warmup, tail) = tail.split_at(tail.len().saturating_sub(tail_bytes));
    // Prime the isolated meter on the available music before the analysis
    // window. A saved gain is already applied in the decoder.
    let [mut out, input] = live.map(|gain| gain.map(|_| Level::default()));
    if let Some(level) = &mut out {
        let start = if warmup.is_empty() { tail } else { warmup };
        level.prime(&start[..start.len().min(RATE / 100 * FRAME)].to_vec().into());
        advance(level, warmup);
    }
    let mut plan = Plan::prepare(
        tail,
        &head[..head_bytes(lookahead).min(head.len())],
        (limit * RATE as f64) as usize,
        length,
        true,
        hints,
        (out.clone(), input.clone()),
    )?;
    // Drawing consumes a copy of the tempo-corrected tail. Keep the
    // original plan for the main player's exact first mixed frame.
    plan.info = render(plan.clone(), tail, head, length)?;
    if let (Some(level), Some(meter)) = (&mut out, live[0]) {
        // Begin the real lead-in at exactly the level used by the planner.
        let at = (tail.len() / FRAME).checked_sub(plan.target())?;
        advance(level, &tail[..at.saturating_sub(4 * RATE) * FRAME]);
        *meter.0.lock() = level.clone();
    }
    Some(plan)
}

fn advance(level: &mut Level, pcm: &[u8]) {
    for &[a, b, c, d] in pcm.as_chunks::<FRAME>().0 {
        level.apply([i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])]);
    }
}

fn render(mut plan: Plan, tail: &[u8], head: &[u8], length: usize) -> Option<Value> {
    let at = (tail.len() / FRAME).checked_sub(plan.target())?;
    let join = length.checked_sub(plan.target())?;
    let before = at.min(4 * RATE);
    let end = plan.leading + plan.frames;
    let after = (head.len() / FRAME).checked_sub(end)?.min(5 * RATE);
    let first = (at - before) * FRAME;
    let prefix = &tail[first..at * FRAME];
    let mut old = Buffers {
        pcm: tail[at * FRAME..].to_vec().into(),
        frames: join as u64,
        ..Default::default()
    };
    let mut next = Buffers::default();
    let (_, seconds) = plan.transfer(
        &mut old,
        &mut next,
        head[..(end + after) * FRAME].to_vec().into(),
    )?;
    let total = before + plan.frames + after;
    // The transferred PCM includes tempo correction and any loop. Draw
    // these sources before applying the separately reported gain curves.
    let outgoing = &next.fade.as_mut()?.pcm.make_contiguous()[..plan.frames * FRAME];
    let a = bands(
        prefix
            .as_chunks::<FRAME>()
            .0
            .iter()
            .chain(outgoing.as_chunks::<FRAME>().0),
        0,
        total,
    );
    let b = bands(
        next.pcm.make_contiguous().as_chunks::<FRAME>().0.iter(),
        before,
        total,
    );
    let peak = a
        .iter()
        .chain(&b)
        .map(|row| row.iter().sum::<f32>())
        .fold(1., f32::max);
    let wave = [a, b].map(|track| {
        track
            .into_iter()
            .map(|row| row.map(|x| (255. * x / peak).round() as u8))
            .collect::<Vec<_>>()
    });
    plan.info["waveform"] = json!(wave);
    plan.info["seconds"] = seconds.into();
    plan.info["before"] = (before as f64 / RATE as f64).into();
    plan.info["after"] = (after as f64 / RATE as f64).into();
    plan.info["join"] = (join as f64 / RATE as f64).into();

    Some(plan.info)
}

// The two rows use the same timeline and level scale. Integrate both
// channels independently to retain panned and opposite-phase material.
fn bands<'a>(
    frames: impl Iterator<Item = &'a [u8; FRAME]>,
    offset: usize,
    total: usize,
) -> Vec<[f32; 3]> {
    const COLUMNS: usize = 640;
    let mut bins = vec![[0.; 3]; COLUMNS];
    let mut low = [0.; 2];
    let mut top = [0.; 2];
    for (i, frame) in frames.enumerate() {
        let row = &mut bins[(i + offset) * COLUMNS / total];
        for (ch, &sample) in frame.as_chunks::<2>().0.iter().enumerate() {
            let x = f32::from(i16::from_le_bytes(sample));
            // Same 150 Hz and 3 kHz splits as the automatic EQ meter.
            low[ch] += 0.021145 * (x - low[ch]);
            top[ch] += 0.3478 * (x - top[ch]);
            row[0] += low[ch].powi(2);
            row[1] += (top[ch] - low[ch]).powi(2);
            row[2] += (x - top[ch]).powi(2);
        }
    }
    for value in bins.iter_mut().flatten() {
        *value = value.sqrt();
    }
    bins
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_cues_and_waveforms_follow_the_playable_clip() {
        let left = [8000i16.to_le_bytes(), [0; 2]].concat().repeat(9 * RATE);
        let right = [[0; 2], (-8000i16).to_le_bytes()].concat().repeat(9 * RATE);
        let old = [left, vec![0; 2 * RATE * FRAME]].concat();
        let new = [vec![0; 2 * RATE * FRAME], right].concat();
        let hints = CueHints {
            intro: 2.,
            outro: 2.,
            incoming_seconds: 11.,
            ..Default::default()
        };
        let plan = render_preview(&old, &new, 11., hints, [None, None]).unwrap();
        let info = &plan.info;
        let frames = |k: &str| (info[k].as_f64().unwrap() * RATE as f64).round() as usize;
        let before = frames("before");
        let seconds = frames("seconds");
        assert_eq!(before, 4 * RATE);
        assert!(frames("intro") > RATE && frames("outro") > RATE);
        assert!(seconds <= 11 * RATE / 3);
        assert_eq!(frames("join") + seconds + frames("outro"), 11 * RATE);
        assert!(info["envelope"].as_array().unwrap().len() > 1);
        assert_eq!(frames("join") + plan.target(), 11 * RATE);
        assert_eq!(plan.leading, frames("intro"));
        let waves = &info["waveform"];
        for i in [0, 1] {
            assert_eq!(waves[i].as_array().unwrap().len(), 640);
            assert_eq!(waves[i][(1 - i) * 639], json!([0, 0, 0]));
            assert_ne!(waves[i][i * 639], json!([0, 0, 0]));
        }
    }

    #[test]
    fn retimed_audio_uses_source_time_for_the_cut_and_device_time_for_both_rows() {
        let tail = vec![0; 6 * RATE * FRAME];
        let head = vec![0; 4 * RATE * FRAME];
        let mut plan = Plan::plain(2 * RATE).unwrap();
        let stereo = [6000i16.to_le_bytes(), (-6000i16).to_le_bytes()].concat();
        plan.retimed = Some((2 * RATE + RATE / 10, stereo.repeat(2 * RATE).into()));
        let info = render(plan, &tail, &head, 90 * RATE).unwrap();
        assert_eq!(info["join"], 87.9);
        assert_eq!(info["before"], 3.9);
        assert_eq!(info["seconds"], 2.);
        assert_eq!(info["after"], 2.);
        assert_ne!(info["waveform"][0][400], json!([0, 0, 0]));
        assert_eq!(info["waveform"][1][400], json!([0, 0, 0]));
    }

    #[test]
    fn reject_incomplete_frames_and_limit_short_previews() {
        let pcm = [3000i16.to_le_bytes(), (-3000i16).to_le_bytes()]
            .concat()
            .repeat(3 * RATE);
        let hints = CueHints {
            incoming_seconds: 3.,
            ..CueHints::default()
        };
        for bad in [&pcm[..0], &pcm[1..], &pcm[..FRAME]] {
            assert!(render_preview(bad, &pcm, 3., hints, [None, None]).is_none());
            assert!(render_preview(&pcm, bad, 3., hints, [None, None]).is_none());
        }
        let info = render_preview(
            &pcm,
            &pcm,
            3.,
            hints,
            [Some(&LiveGain::default()), Some(&LiveGain::default())],
        )
        .unwrap()
        .info;
        assert!(info["seconds"].as_f64().unwrap() <= 1.);
        assert!(info["after"].as_f64().unwrap() < 3.);
    }
}
