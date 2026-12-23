//! Optional offline check using local, already normalized stereo PCM.
//! Feed the same planner, transfer and output callback as live playback.
use super::*;
use std::{fs, io::Write, path::PathBuf};

#[test]
#[ignore = "Set LUMA_PAIR_DIR to a folder containing outgoing.s16 and incoming.s16"]
fn render_local_pair() {
    let dir = PathBuf::from(std::env::var_os("LUMA_PAIR_DIR").expect("LUMA_PAIR_DIR"));
    let first = fs::read(dir.join("outgoing.s16")).unwrap();
    let second = fs::read(dir.join("incoming.s16")).unwrap();
    assert!(first.len().is_multiple_of(FRAME) && second.len().is_multiple_of(FRAME));
    let length = first.len() / FRAME;
    let budget = length.min(second.len() / FRAME) / 3;
    let mut hints = CueHints::default();
    let mut track_frames = length;
    let mut lookahead = budget as f64 / RATE as f64;
    let path = dir.join("cues.json");
    if path.try_exists().unwrap() {
        let marks: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let seconds = |key: &str| {
            marks[key]
                .as_f64()
                .filter(|v| (0.15..=24.).contains(v))
                .unwrap_or_default()
        };
        hints.intro = seconds("intro");
        hints.outro = seconds("outro");
        let duration = |key: &str, pcm: &[u8]| {
            marks[key]
                .as_f64()
                .unwrap_or_default()
                .max((pcm.len() / FRAME) as f64 / RATE as f64)
        };
        hints.incoming_seconds = duration("dur_b", &second);
        let outgoing = duration("dur_a", &first);
        track_frames = (outgoing * RATE as f64).round() as usize;
        lookahead = outgoing.min(hints.incoming_seconds) / 3.;
        hints.reference =
            Reference::pair(&marks["from"], &marks["to"]).filter(|r| r.compatible(outgoing));
    }
    // Mirror the player's extra reserve for measured quiet sections.
    let max = budget.min(MAX_SECONDS as usize * RATE);
    let window = max as f64 / RATE as f64;
    let reserve = TAIL_SECONDS
        .max(hints.outro + window + 6.)
        .max(hints.reference.map_or(0., |r| r.reserve()));
    let tail_bytes = ((reserve + 1.) * RATE as f64) as usize * FRAME;
    let tail = &first[first.len().saturating_sub(tail_bytes)..];
    let head_seconds = HEAD_SECONDS
        .min(lookahead)
        .max(hints.reference.map_or(0., |r| r.head()))
        .max((hints.intro + window).min(hints.incoming_seconds - 1.25));
    let head = &second[..head_bytes(head_seconds).min(second.len())];
    let mut plan = Plan::prepare(tail, head, max, track_frames, true, hints, (None, None))
        .expect("no automatic transition");
    let join = length - plan.target();
    let mut old = Buffers {
        pcm: first[join * FRAME..].to_vec().into(),
        frames: (track_frames - plan.target()) as u64,
        ..Default::default()
    };
    let mut next = Buffers {
        volume: [1., 1.],
        ..Default::default()
    };
    let (_, seconds) = plan
        .transfer(&mut old, &mut next, head.to_vec().into())
        .unwrap();
    let render = plan.frames + plan.recovery;
    let mut mix = vec![0_i16; 2 * render];
    for block in mix.chunks_mut(882) {
        assert_eq!(next.render(block), block.len() / 2);
    }
    assert!(next.fade.as_ref().unwrap().done());
    let rest = (plan.leading + render) * FRAME;
    assert_eq!(mix.last().unwrap().to_le_bytes(), second[rest - 2..rest]);
    // Keep rendering beyond the handoff so the dry suffix is checked
    // against actual callback output, including any vocal entrance.
    let check = (head.len() - rest).min(2 * RATE * FRAME);
    let mut dry = vec![0i16; check / 2];
    assert_eq!(next.render(&mut dry), check / FRAME);
    assert!(
        dry.iter()
            .flat_map(|x| x.to_le_bytes())
            .eq(second[rest..rest + check].iter().copied())
    );
    plan.info["join_frames"] = join.into();
    plan.info["output_frames"] = plan.frames.into();
    plan.info["lead_frames"] = plan.leading.into();
    plan.info["recovery_frames"] = plan.recovery.into();
    plan.info["seconds"] = seconds.into();
    let mut pcm = fs::File::create_new(dir.join("mix.s16")).unwrap();
    let mut report = fs::File::create_new(dir.join("mix.json")).unwrap();
    pcm.write_all(&first[..join * FRAME]).unwrap();
    pcm.write_all(&mix.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>())
        .unwrap();
    pcm.write_all(&second[rest..]).unwrap();
    serde_json::to_writer_pretty(&mut report, &plan.info).unwrap();
    for k in ["incoming", "outgoing", "envelope"] {
        plan.info.as_object_mut().unwrap().remove(k);
    }
    println!("{}", plan.info);
}
