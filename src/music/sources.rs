//! Two complete audio renditions of one catalogue entry, never a new search.
use super::{Stream, Track, host, http, string};
use anyhow::Result;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Secondary {
    stream: Stream,
    preferred: AtomicBool,
}

fn restricted(f: &Value) -> bool {
    f["is_drm"] == true
        || f["has_drm"] == true
        || ["format_note", "format_id"].iter().any(|k| {
            let label = string(f, k).to_lowercase();
            [
                "preview",
                "sample",
                "descriptive",
                "audio description",
                "dubbed",
            ]
            .iter()
            .any(|s| label.contains(s))
        })
}

fn bitrate(format: &Value) -> f64 {
    format["abr"]
        .as_f64()
        .or_else(|| {
            (format["vcodec"] == "none")
                .then(|| format["tbr"].as_f64())
                .flatten()
        })
        .unwrap_or_default()
}

pub(super) fn secondary(info: &Value, primary: &Value) -> Option<Secondary> {
    if restricted(info) || restricted(primary) {
        return None;
    }
    let url = string(primary, "url");
    let origin = host(url);
    let min_rate = (bitrate(primary) * 0.7).max(96.);
    let stereo = primary["audio_channels"].as_u64().unwrap_or(2) >= 2;
    let candidate = info["formats"]
        .as_array()?
        .iter()
        .filter(|f| {
            let other = string(f, "url");
            let duration = f["duration"].as_f64().zip(info["duration"].as_f64());
            other != url
                && http(other)
                && f["vcodec"] == "none"
                && !matches!(string(f, "acodec"), "" | "none" | "unknown")
                && !restricted(f)
                && string(f, "language") == string(primary, "language")
                && !(stereo && f["audio_channels"] == 1)
                && bitrate(f) >= min_rate
                && duration.is_none_or(|(a, b)| (a - b).abs() <= 2.)
        })
        .max_by_key(|f| (host(string(f, "url")) != origin, bitrate(f) as u32))?;
    Some(Secondary {
        stream: Stream::from_format(candidate, info).ok()?,
        preferred: AtomicBool::new(false),
    })
}

impl Track {
    pub fn streams(&self) -> (&Stream, Option<&Stream>) {
        match &self.secondary {
            Some(other) if other.preferred.load(Ordering::Relaxed) => {
                (&other.stream, Some(&self.audio))
            }
            Some(other) => (&self.audio, Some(&other.stream)),
            None => (&self.audio, None),
        }
    }

    // Only the first usable result wins. Dropping the other future also
    // drops its kill-on-drop child. A fast error never beats valid audio.
    pub async fn fastest<'a, T, F: Future<Output = Result<T>>>(
        &'a self,
        open: impl Fn(&'a Stream) -> F,
    ) -> Result<T> {
        let Some(other) = &self.secondary else {
            return open(&self.audio).await;
        };
        let primary = open(&self.audio);
        let alternate = open(&other.stream);
        tokio::pin!(primary, alternate);
        let (won, result) = tokio::select! {
            biased;
            r = &mut primary => match r {
                Ok(v) => (false, v),
                Err(e) => (true, alternate.await.map_err(|_| e)?),
            },
            r = &mut alternate => match r {
                Ok(v) => (true, v),
                Err(_) => (false, primary.await?),
            }
        };
        other.preferred.store(won, Ordering::Relaxed);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::parse_track;
    use serde_json::json;

    fn info() -> Value {
        let a = json!({"url":"https://one.test/a", "vcodec":"none","acodec":"opus",
            "language":"en","abr":150,"duration":201,"audio_channels":2});
        let mut b = a.clone();
        b["url"] = json!("https://two.test/b");
        json!({"duration":201,"requested_formats":[a],"formats":[a,b]})
    }

    #[test]
    fn only_a_comparable_rendition_of_the_same_recording_can_race() {
        let valid = info();
        assert!(parse_track(&valid, "").unwrap().secondary.is_some());
        for (k, v) in [
            ("language", json!("fr")),
            ("format_note", json!("Preview")),
            ("duration", json!(30)),
            ("audio_channels", json!(1)),
            ("is_drm", json!(true)),
            ("vcodec", json!("avc1")),
            ("abr", json!(48)),
            ("url", json!("file:///other")),
            ("url", json!("https://one.test/a")),
        ] {
            let mut bad = valid.clone();
            bad["formats"][1][k] = v;
            assert!(parse_track(&bad, "").unwrap().secondary.is_none(), "{k}");
        }
    }

    #[tokio::test]
    async fn a_fast_error_cannot_win_and_the_cache_uses_the_winner() {
        let t = parse_track(&info(), "").unwrap();
        for winning in ["https://two.test/b", "https://one.test/a"] {
            let url = t
                .fastest(|s| async move {
                    anyhow::ensure!(s.url == winning, "unavailable");
                    tokio::task::yield_now().await;
                    Ok(s.url.clone())
                })
                .await
                .unwrap();
            assert_eq!(url, winning);
            assert_eq!(t.streams().0.url, winning);
        }
    }

    #[tokio::test]
    #[ignore = "Runs two loopback HTTP audio sources and FFmpeg without opening a device"]
    async fn first_decoded_frame_wins_over_the_slow_primary() {
        use axum::{Router, routing::get};
        use std::{
            sync::Arc,
            time::{Duration, Instant},
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/{name}",
            get(
                |axum::extract::Path(name): axum::extract::Path<String>| async move {
                    if name == "slow.wav" {
                        tokio::time::sleep(Duration::from_millis(450)).await;
                    }
                    let mut data = b"RIFF".to_vec();
                    data.extend((176400u32 + 36).to_le_bytes());
                    data.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
                    data.extend(44100u32.to_le_bytes());
                    data.extend(176400u32.to_le_bytes());
                    data.extend(b"\x04\0\x10\0data");
                    data.extend(176400u32.to_le_bytes());
                    data.resize(176444, 0);
                    ([("content-type", "audio/wav")], data)
                },
            ),
        );
        let worker = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut sample = info();
        sample["requested_formats"][0]["url"] = json!(format!("{base}/slow.wav"));
        sample["formats"] = json!([]);
        for racing in [false, true] {
            if racing {
                let mut fast = sample["requested_formats"][0].clone();
                fast["url"] = json!(format!("{base}/fast.wav"));
                sample["formats"] = json!([fast]);
            }
            let track = Arc::new(parse_track(&sample, "").unwrap());
            let source = crate::media::Source {
                track: track.clone(),
                local: None,
                gain: 0.,
                expected: 1.,
            };
            let mut times = Vec::new();
            for _ in 0..5 {
                let start = Instant::now();
                let pcm = source.prepare(0.).await.unwrap();
                times.push(start.elapsed().as_millis());
                assert_eq!(track.streams().0.url.ends_with("/fast.wav"), racing);
                drop(pcm);
            }
            times.sort_unstable();
            println!("parallel={racing} first PCM p50={} ms {times:?}", times[2]);
        }
        worker.abort();
    }
}
