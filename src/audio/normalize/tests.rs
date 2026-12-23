use super::*;
use crate::audio::{Buffers, FRAME, Playback};

fn tone(i: usize, frequency: f64, peak_db: f64) -> [i16; 2] {
    let phase = i as f64 * frequency * std::f64::consts::TAU / RATE as f64;
    let value = (phase.sin() * 32767. * 10_f64.powf(peak_db / 20.)).round() as i16;
    [value, -value]
}

fn peak_db(peak: u16) -> f64 {
    20. * (f64::from(peak) / 32768.).log10()
}

#[test]
fn quiet_and_loud_stereo_converge_without_changing_phase() {
    for db in [-24., -4.] {
        let mut processor = Level::default();
        let mut peak = 0;
        for i in 0..RATE * 2 {
            let [l, r] = processor.apply(tone(i, 1000., db));
            assert_eq!(l, -r);
            if i >= RATE {
                peak = peak.max(l.unsigned_abs());
            }
        }
        assert!(
            (peak_db(peak) + 14.).abs() < 0.15,
            "input {db}, output {}",
            peak_db(peak)
        );
    }
}

#[test]
fn protecting_a_lead_defers_only_the_initial_boost() {
    let mut gain = Level::default();
    gain.protect_lead(2 * RATE);
    for i in 0..4 * RATE {
        let frame = tone(i, 1000., -26.);
        assert_eq!(gain.apply(frame), frame);
    }
    let blocks = gain.blocks;
    gain.protect_lead(5 * RATE);
    for i in 0..RATE {
        gain.apply(tone(i, 1000., -26.));
    }
    assert!(gain.blocks > blocks && gain.gain > 1.1 && gain.gain < 3.);
    let mut loud = Level::default();
    loud.protect_lead(2 * RATE);
    for i in 0..RATE {
        loud.apply(tone(i, 1000., -4.));
    }
    assert!(loud.gain < 0.4);
}

#[test]
fn noise_does_not_raise_the_gain_and_peaks_are_stereo_linked() {
    let mut processor = Level::default();
    for i in 0..RATE {
        let soft = tone(i, 400., -60.);
        assert_eq!(processor.apply(soft), soft);
    }
    for i in 0..RATE * 2 {
        processor.apply(tone(i, 600., -30.));
    }
    let gain = processor.gain;
    assert!(gain > 3.9);
    for _ in 0..RATE * 3 {
        assert_eq!(processor.apply([0; 2]), [0; 2]);
    }
    assert!((gain - processor.gain).abs() < 0.001);
    let [l, r] = processor.apply([i16::MIN, 16384]);
    assert_eq!(l, -(CEILING as i16));
    assert_eq!(r, CEILING as i16 / 2);
    for i in 0..RATE {
        let frame = processor.apply(tone(i, 80., 0.));
        assert!(frame.iter().all(|v| f64::from(v.unsigned_abs()) <= CEILING));
    }
}

fn render(b: &mut Buffers, pcm: &[[i16; 2]]) -> Vec<i16> {
    b.pcm
        .extend(pcm.iter().flatten().flat_map(|x| x.to_le_bytes()));
    assert_eq!(b.pcm.len(), pcm.len() * FRAME);
    let mut result = vec![0; pcm.len() * 2];
    assert_eq!(b.render(&mut result), pcm.len());
    result
}

#[test]
fn loud_opening_is_attenuated_without_delaying_the_first_frame() {
    let p = Playback::new();
    p.normalize_live(LiveGain::default());
    p.volume(1., 1.);
    let pcm: Vec<_> = (1..=RATE / 100).map(|i| tone(i, 1000., -4.)).collect();
    let out = render(&mut p.buffers.lock(), &pcm);
    assert!(out[0] > 0);
    let peak = out.iter().map(|x| x.unsigned_abs()).max().unwrap();
    assert!((peak_db(peak) + 14.).abs() < 0.3);
    assert_eq!(p.played(), 0.01);
    let single = p.successor();
    single.normalize_live(LiveGain::default());
    single.volume(1., 1.);
    assert_eq!(render(&mut single.buffers.lock(), &pcm[..1]), pcm[0]);
}

#[test]
fn gain_is_track_local_and_volume_and_analyzer_remain_independent() {
    let p = Playback::new();
    let live = LiveGain::default();
    p.normalize_live(live.clone());
    p.volume(0.5, 0.25);
    p.require_stream();
    let pcm: Vec<_> = (0..RATE / 100).map(|i| tone(i, 1000., -24.)).collect();
    let mut primary = vec![];
    let mut mirror = vec![0; pcm.len() * 2];
    {
        let mut b = p.buffers.lock();
        b.mirror = Some(VecDeque::new());
        for _ in 0..200 {
            primary = render(&mut b, &pcm);
            b.render_mirror(&mut mirror);
        }
    }
    assert_eq!(p.heard(), 2.);
    assert_eq!(p.played(), 2.);
    assert!(
        primary
            .iter()
            .zip(&mirror)
            .all(|(&x, &y)| (x - 2 * y).abs() <= 1)
    );
    let resumed = p.successor();
    resumed.normalize_live(live);
    resumed.volume(0.5, 0.25);
    assert_eq!(render(&mut resumed.buffers.lock(), &pcm), primary);
    let bypass = p.successor();
    bypass.volume(1., 0.);
    for _ in 0..5 {
        let raw = render(&mut bypass.buffers.lock(), &pcm);
        assert_eq!(raw, pcm.as_flattened());
    }
    assert_eq!(p.levels(), bypass.levels());
    assert!(primary.iter().max() > pcm.as_flattened().iter().max());
}

fn mix(i: usize, db: f64) -> [i16; 2] {
    let t = i as f64 / RATE as f64;
    let wave = |hz: f64| (std::f64::consts::TAU * hz * t).sin();
    let kick = wave(55.) * (-16. * (t % 0.5)).exp();
    let hat = wave(5800.) * (-80. * (t % 0.25)).exp();
    let melody = wave([330., 440., 550., 660.][(t * 2.) as usize % 4]);
    let bass = wave(110.);
    let level = 32767. * 10_f64.powf(db / 20.);
    [-1., 1.].map(|pan| {
        ((0.4 * kick + 0.23 * bass + 0.25 * melody + 0.12 * hat * pan) * level).round() as i16
    })
}

#[tokio::test]
#[ignore = "Independent FFmpeg ebur128 measurement on synthetic PCM. No output device."]
async fn live_loudness_measurements() {
    use std::{process::Stdio, time::Instant};
    use tokio::io::AsyncWriteExt;
    async fn meter(samples: &[[i16; 2]]) -> (f64, f64) {
        let mut ffmpeg = crate::music::command("ffmpeg");
        let mut child = ffmpeg
            .args([
                "-hide_banner",
                "-nostats",
                "-f",
                "s16le",
                "-ar",
                "44100",
                "-ac",
                "2",
                "-i",
                "pipe:0",
                "-af",
                "ebur128=peak=true:framelog=quiet",
                "-f",
                "null",
                "-",
            ])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pcm: Vec<u8> = samples
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        child.stdin.take().unwrap().write_all(&pcm).await.unwrap();
        let output = child.wait_with_output().await.unwrap();
        assert!(output.status.success());
        let log = String::from_utf8_lossy(&output.stderr);
        let number = |key: &str| {
            log.lines()
                .rev()
                .find_map(|s| {
                    s.trim()
                        .strip_prefix(key)?
                        .split_whitespace()
                        .next()?
                        .parse::<f64>()
                        .ok()
                })
                .unwrap()
        };
        (number("I:"), number("Peak:"))
    }
    for (hz, db) in [
        (1000., -24.),
        (1000., -4.),
        (80., -20.),
        (6000., -18.),
        (0., -16.),
        (0., 0.),
    ] {
        let raw: Vec<_> = (0..RATE * 8)
            .map(|i| {
                if hz == 0. {
                    mix(i, db)
                } else {
                    tone(i, hz, db)
                }
            })
            .collect();
        let mut leveled = raw.clone();
        let mut measurements = vec![];
        for enabled in [false, true] {
            let p = Playback::new();
            p.volume(1., 1.);
            if enabled {
                p.normalize_live(LiveGain::default());
            }
            let mut b = p.buffers.lock();
            let mut times = Vec::new();
            for (input, output) in raw.chunks(RATE / 100).zip(leveled.chunks_mut(RATE / 100)) {
                b.pcm
                    .extend(input.iter().flatten().flat_map(|x| x.to_le_bytes()));
                let start = Instant::now();
                let n = b.render(output.as_flattened_mut());
                times.push(start.elapsed());
                assert_eq!(n, input.len());
            }
            if !enabled {
                assert!(raw == leveled);
            }
            times.sort_unstable();
            measurements.push((times[399], times[759]));
        }
        let (before, _) = meter(&raw).await;
        let (after, peak) = meter(&leveled).await;
        println!(
            "{hz} Hz (0=mix): {before} -> {after} LUFS, {peak} dBTP, (p50,p95) for 10ms callback [off,on]={measurements:?}"
        );
        assert!((after + 14.).abs() < 1.);
        assert!(peak <= 0.);
    }
}
