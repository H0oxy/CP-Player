use super::*;
use crate::media::latency::{report, sample_count};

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
