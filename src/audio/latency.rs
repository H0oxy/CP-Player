use super::*;
use crate::media::latency::{report, sample_count};

#[tokio::test]
#[ignore = "Requires Windows audio. Measures consecutive 200 ms silent tracks at zero volume."]
async fn handoff_latency() {
    let runs = sample_count();
    for dual in [false, true] {
        let side = if dual {
            devices().into_iter().next().unwrap()
        } else {
            String::new()
        };
        let silence = vec![0; FRAME * RATE / 5];
        for reuse in [false, true] {
            let mut playback = Playback::new();
            let mut previous = [None; 2];
            let mut gaps = [Vec::new(), Vec::new()];
            let mut opens = Vec::new();
            for run in 0..=runs {
                playback = if reuse {
                    playback.successor()
                } else {
                    Playback::new()
                };
                playback.volume(0., 0.);
                if dual {
                    playback.require_stream();
                }
                let start = Instant::now();
                let mut out = Output::open(playback.clone(), "", &side, |e| panic!("{e}")).unwrap();
                if run > 0 {
                    opens.push(start.elapsed());
                }
                out.write(&silence).await.unwrap();
                out.finish().await.unwrap();
                assert_eq!(playback.played(), 0.2);
                assert_eq!(playback.heard(), 0.2);
                for i in 0..=usize::from(dual) {
                    let (first, last) = playback.callback_times(i == 1);
                    if let Some(end) = previous[i] {
                        gaps[i].push(first.duration_since(end));
                    }
                    previous[i] = Some(last);
                }
            }
            let mode = format!("dual={dual}, reuse={reuse}");
            report(&format!("open, {mode}"), &mut opens);
            report(&format!("primary callback interval, {mode}"), &mut gaps[0]);
            if dual {
                report(&format!("mirror callback interval, {mode}"), &mut gaps[1]);
            }
        }
    }
}

#[tokio::test]
#[ignore = "Requires a Windows audio device. Only zero-valued PCM, both volumes zero."]
async fn output_latency() {
    let runs = sample_count();
    for dual in [false, true] {
        let side = if dual {
            devices().into_iter().next().unwrap()
        } else {
            String::new()
        };
        let mut tails = Vec::new();
        for run in 0..=runs {
            let p = Playback::new();
            p.volume(0., 0.);
            if dual {
                p.require_stream();
            }
            let mut out = Output::open(p.clone(), "", &side, |e| panic!("{e}")).unwrap();
            out.write(&vec![0; FRAME * RATE / 5]).await.unwrap();
            out.finish().await.unwrap();
            let delay = p.buffers.lock().last_frame.unwrap().elapsed();
            assert_eq!(p.played(), 0.2);
            assert_eq!(p.heard(), 0.2);
            if run > 0 {
                tails.push(delay);
            }
        }
        report(
            &format!("last primary callback to finish, mirror={dual}"),
            &mut tails,
        );
    }
}
