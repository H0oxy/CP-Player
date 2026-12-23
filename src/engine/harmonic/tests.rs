use super::*;
mod fast;
mod refresh;
use std::f64::consts::TAU;

fn synthetic(hz: [f64; 3], bpm: usize, lead: usize, tail: usize) -> Vec<u8> {
    let mut pcm = vec![0; lead * 16000];
    for i in 0..8000 * 12 {
        let t = i as f64 / 8000.;
        let beat = (t * bpm as f64 / 60.).fract();
        let envelope = if beat < 0.08 { 1. } else { 0.15 };
        let tone = hz.iter().map(|pitch| (t * TAU * pitch).sin()).sum::<f64>();
        pcm.extend(((tone * 8000. * envelope) as i16).to_le_bytes());
    }
    pcm.resize(pcm.len() + tail * 16000, 0);
    pcm
}

#[test]
fn saved_profiles_follow_canonical_recordings_and_reject_bad_annotations() {
    let rows = vec![
        json!({"url":"https://youtu.be/abcd1234567","duration":180,"mix_key":"8A","mix_bpm":125,"mix_intro":0.1,"mix_outro":1.2}),
        json!({"url":"https://example.test/other","duration":120,"mix_intro":0.3}),
        json!({"url":"https://example.test/bad","mix_key":"99A","mix_intro":0.0}),
    ];
    let tracks = vec![
        json!({"url":"https://example.test/other","duration":200}),
        json!({"url":"https://www.youtube.com/watch?v=abcd1234567","duration":180}),
        json!({"url":"https://example.test/bad"}),
    ];
    let found = reuse(vec![Arc::new(rows)], &tracks, &[0, 1, 2]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, 1);
    assert_eq!(found[0].1.bpm, Some(125));
    assert_eq!(found[0].1.key, Some((8, 'A')));
    assert_eq!(found[0].1.outro, Some(12));
}

#[test]
fn recognizes_synthetic_tempo_relative_keys_and_soft_sections() {
    for (hz, bpm, key) in [
        ([261.63, 329.63, 392.00], 120, (8, 'B')),
        ([220., 261.63, 329.63], 100, (8, 'A')),
        ([196., 246.94, 293.66], 150, (9, 'B')),
    ] {
        let pcm = synthetic(hz, bpm, 2, 3);
        let profile = measure(&pcm, None, true);
        assert_eq!(profile.bpm, Some(bpm as u32), "{profile:?}");
        assert_eq!(profile.key, Some(key), "{profile:?}");
        assert_eq!(profile.intro, Some(20));
        // The soft sustain after the final beat counts toward the outro.
        assert_eq!(profile.outro, Some((30 + 600 / bpm - 1) as u16));
    }
    assert!(!measure(&[0; 32000], None, true).valid());
}

#[test]
fn smart_neighbors_follow_the_actual_ending_even_if_track_summaries_agree() {
    let opening = synthetic([261.63, 329.63, 392.], 120, 0, 0);
    let ending = synthetic([196., 246.94, 293.66], 150, 0, 0);
    let bridge = measure(&opening, Some(&ending), false);
    let same_start = measure(&opening, Some(&opening), false);
    let matching = measure(&ending, Some(&opening), false);
    let tracks: Vec<_> = (0..3).map(|i| json!({"id":i})).collect();
    let mut profiles = [bridge, same_start, matching];
    for p in &mut profiles {
        p.bpm = Some(120);
        p.key = Some((8, 'B'));
        p.intro = Some(0);
        p.outro = Some(0);
    }
    let (result, order) = arrange(&tracks, &profiles).unwrap();
    assert_eq!(result[1]["id"], 2);
    assert!(result[1].get("head").is_none());
    assert_eq!(order, [0, 2, 1]);
}

#[test]
fn smart_order_uses_tempo_camelot_and_energy_and_keeps_unknown_songs() {
    let tracks: Vec<_> = (0..6).map(|id| json!({"title":id})).collect();
    let first = Profile {
        bpm: Some(120),
        key: Some((12, 'A')),
        intro: Some(0),
        outro: Some(40),
        ..Default::default()
    };
    let profiles = [
        first,
        Profile::default(),
        Profile {
            key: Some((6, 'A')),
            intro: Some(40),
            ..first
        },
        Profile {
            key: Some((1, 'A')),
            intro: Some(40),
            ..first
        },
        Profile {
            key: Some((12, 'B')),
            intro: Some(100),
            bpm: Some(122),
            ..first
        },
        Profile::default(),
    ];
    let (rows, order) = arrange(&tracks, &profiles).unwrap();
    assert_eq!(order, [0, 3, 4, 2, 1, 5]);
    assert!(rows.iter().zip(order).all(|(row, i)| row["title"] == i));
    assert!(arrange(&tracks[..2], &profiles[..2]).is_none());
    assert!(tracks[0].get("mix_bpm").is_none());
}

#[test]
fn smart_order_keeps_exact_and_double_time_neighbors_beyond_512_candidates() {
    let tracks: Vec<_> = (0..1000).map(|id| json!({"title":id})).collect();
    let profile = |bpm| Profile {
        bpm: Some(bpm),
        ..Default::default()
    };
    for start in [80, 160] {
        for count in [512, 513, 514, 1000] {
            let mut profiles = vec![profile(110); count];
            profiles[0] = profile(start);
            profiles[count - 1] = profile(160);
            let (sorted, _) = arrange(&tracks[..count], &profiles).unwrap();
            let expected = [0, count - 1].into_iter().chain(1..count - 1);
            assert!(sorted.iter().zip(expected).all(|(t, i)| t["title"] == i));
        }
    }
}

async fn finished(inner: &Shared) -> Value {
    let budget = 12 + inner.lock().harmonic.total as u64 / 2;
    timeout(Duration::from_secs(budget), async {
        loop {
            let status = inner.lock().harmonic_status();
            if status["state"] != "running" {
                return status;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn completed_mix_skips_unmeasurable_rows_on_reenable_but_not_after_edits() {
    use axum::{Router, routing::get};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    // A silent recording has no valid profile. The other 14/15 songs
    // have usable annotations, so rescanning used to restart at 93%.
    let hits = Arc::new(AtomicUsize::new(0));
    let requests = hits.clone();
    let server = Router::new().route(
        "/silent.wav",
        get(move || {
            requests.fetch_add(1, Relaxed);
            async { wav(&[0; 32000]) }
        }),
    );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/silent.wav", socket.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    let pid = inner.lock().lib.active.clone();
    let other = {
        let mut e = inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        let other = e.lib.create("Other", false, "");
        let mut rows: Vec<_> = (0..14)
            .map(|i| json!({"url":format!("https://example.test/{i}"), "mix_bpm":120, "mix_intro":0.1}))
            .collect();
        e.lib.add(&other, rows[..2].to_vec());
        rows.insert(1, json!({"url":url}));
        e.lib.add(&pid, rows);
        e.harmonic_start(inner.clone(), &pid);
        other
    };
    let first = finished(inner).await;
    assert_eq!(first["state"], "done", "{first}");
    assert_eq!(first["analyzed"], 14);
    assert_eq!(hits.load(Relaxed), 1);
    inner.lock().harmonic_start(inner.clone(), &other);
    assert_eq!(finished(inner).await["state"], "done");
    {
        let mut e = inner.lock();
        e.harmonic_off(&pid);
        e.lib
            .update_tracks(&pid, vec![(1, url.clone(), json!({"title":"Fresh"}))]);
        let repeat = e.harmonic_start(inner.clone(), &pid);
        assert_eq!(repeat["processed"], 15);
        assert!(repeat["eta_seconds"].is_null());
        // A change during ordering should affect the following attempt.
        e.s["music_sites"] = json!(["127.0.0.1", "extra.invalid"]);
    }
    let repeat = finished(inner).await;
    assert_eq!(repeat["state"], "done", "{repeat}");
    assert_eq!(repeat["analyzed"], 14);
    assert_eq!(hits.load(Relaxed), 1);
    {
        let mut e = inner.lock();
        e.harmonic_off(&pid);
        assert_eq!(e.lib.get(&pid).unwrap().tracks[1]["title"], "Fresh");
        e.harmonic_start(inner.clone(), &pid);
    }
    assert_eq!(finished(inner).await["state"], "done");
    assert_eq!(hits.load(Relaxed), 2);
    {
        let mut e = inner.lock();
        e.harmonic_off(&pid);
        e.lib
            .add(&pid, vec![json!({"url":"https://unknown.invalid/new"})]);
        e.harmonic_start(inner.clone(), &pid);
    }
    assert_eq!(finished(inner).await["state"], "done");
    assert_eq!(hits.load(Relaxed), 3);
    server.abort();
    {
        let mut e = inner.lock();
        e.harmonic_off(&pid);
        // A later playback measurement takes precedence over blank rows.
        e.profiles.insert(
            &url_key(&url),
            2.,
            Profile {
                bpm: Some(120),
                intro: Some(1),
                ..Default::default()
            },
        );
        assert_eq!(e.harmonic_start(inner.clone(), &pid)["processed"], 16);
    }
    assert_eq!(finished(inner).await["analyzed"], 15);
    let e = inner.lock();
    let i = e.lib.find(&pid, &url).unwrap();
    assert_eq!(e.lib.get(&pid).unwrap().tracks[i]["mix_bpm"], 120);
}

#[tokio::test]
async fn saved_mix_can_toggle_while_another_playlist_owns_the_scanner() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    // Keep an actual scan pending. A local reorder must never wait for
    // a decoder, even if some of the stored rows have no measurements.
    let cache = inner.lock().cache.clone();
    let mut slots = Vec::new();
    for _ in 0..*crate::media::ANALYSIS_SLOTS {
        slots.push(cache.analysis_slot().await);
    }
    let (pid, other, job) = {
        let mut e = inner.lock();
        let pid = e.lib.active.clone();
        let other = e.lib.create("Scanning", false, "");
        e.s["music_sites"] = json!(["127.0.0.1"]);
        e.lib.add(
            &pid,
            vec![
                json!({"url":"https://example.test/a","mix_bpm":120,"mix_intro":0}),
                json!({"url":"http://127.0.0.1:0/silent.wav"}),
                json!({"url":"https://example.test/b","mix_bpm":121,"mix_outro":0}),
            ],
        );
        e.lib.add(
            &other,
            vec![
                json!({"url":"http://127.0.0.1:0/a.wav"}),
                json!({"url":"http://127.0.0.1:0/b.wav"}),
            ],
        );
        e.harmonic_start(inner.clone(), &other);
        (pid, other, e.harmonic.id)
    };
    for _ in 0..2 {
        let result = timeout(Duration::from_secs(3), Engine::harmonic_enable(inner, &pid))
            .await
            .unwrap();
        assert_eq!(result["state"], "done", "{result}");
        assert_eq!(result["result_pid"], pid);
        let mut e = inner.lock();
        let list = e.lib.get(&pid).unwrap();
        assert!(list.smart_mix());
        assert_eq!(list.tracks[1]["mix_bpm"], 121);
        e.harmonic_off(&pid);
        assert_eq!(
            e.lib.get(&pid).unwrap().tracks[1]["url"],
            "http://127.0.0.1:0/silent.wav"
        );
        assert_eq!(e.harmonic_status()["state"], "running");
        assert_eq!(e.harmonic.pid, other);
        assert_eq!(e.harmonic.id, job);
    }
    // A worker can finish a three-row sort before another future is
    // polled. Edit the snapshot after sorting and before publishing so
    // this exercises the stale-result check on every scheduler.
    let (source, db) = {
        let e = inner.lock();
        (e.lib.get(&pid).unwrap().tracks.clone(), e.profiles.clone())
    };
    let mix = saved_mix(db, &source, None).await.unwrap();
    let mut e = inner.lock();
    e.lib.move_track(&pid, 0, 1, "");
    let stale = e.publish_saved_mix(&pid, &source, mix).unwrap_err();
    assert!(stale["error"].is_string());
    assert!(!e.lib.get(&pid).unwrap().smart_mix());
    assert_eq!(e.harmonic_cancel(job)["state"], "cancelled");
}

#[tokio::test]
async fn metadata_during_analysis_follows_reordered_songs_but_edits_cancel() {
    for edit in ["metadata", "move", "remove"] {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let inner = &app.inner;
        let pid = inner.lock().lib.active.clone();
        {
            let mut e = inner.lock();
            let rows = [("a", 120), ("b", 171), ("c", 120)].map(|(id, bpm)| {
                json!({"url": format!("https://example.test/{id}"), "mix_bpm":bpm, "mix_intro":0.2})
            });
            e.lib.add(&pid, rows.to_vec());
            assert_eq!(e.harmonic_start(inner.clone(), &pid)["state"], "running");
            let meta = json!({"title":"Fresh","artist":"Band","thumbnail":"image","duration":137});
            e.lib
                .update_tracks(&pid, vec![(1, "https://example.test/b".into(), meta)]);
            match edit {
                "move" => e.lib.move_track(&pid, 0, 1, ""),
                "remove" => e.lib.remove(&pid, "https://example.test/c"),
                _ => {}
            }
        }
        let status = finished(inner).await;
        if edit != "metadata" {
            assert_eq!(status["state"], "error", "{edit}");
            assert!(!inner.lock().lib.get(&pid).unwrap().smart_mix());
            continue;
        }
        assert_eq!(status["state"], "done", "{status}");
        let lib = Library::load(dir.path());
        let song = &lib.get(&pid).unwrap().tracks[2];
        assert_eq!(song["url"], "https://example.test/b");
        assert_eq!(song["title"], "Fresh");
        assert_eq!(song["artist"], "Band");
        assert_eq!(song["thumbnail"], "image");
        assert_eq!(song["duration"], 137);
        assert_eq!(song["mix_bpm"], 171);
    }
}

#[tokio::test]
async fn cancelled_stale_and_unrecognized_jobs_never_publish() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    let pid = inner.lock().lib.active.clone();
    {
        let mut e = inner.lock();
        assert_eq!(e.harmonic_status()["state"], "idle");
        e.lib.add(
            &pid,
            vec![
                json!({"url":"https://unknown.invalid/1"}),
                json!({"url":"https://unknown.invalid/2"}),
            ],
        );
        let start = e.harmonic_start(inner.clone(), &pid);
        let job = start["job"].as_u64().unwrap();
        assert_eq!(start["total"], 2);
        assert!(e.harmonic_start(inner.clone(), &pid)["error"].is_string());
        assert_eq!(e.harmonic_cancel(job + 1)["state"], "running");
        assert_eq!(e.harmonic_cancel(job)["state"], "cancelled");
        e.harmonic_start(inner.clone(), &pid);
        e.lib
            .add(&pid, vec![json!({"url":"https://unknown.invalid/3"})]);
    }
    assert_eq!(finished(inner).await["state"], "error");
    inner.lock().harmonic_start(inner.clone(), &pid);
    let status = finished(inner).await;
    assert_eq!(status["state"], "error");
    assert_eq!(status["processed"], 3);
    assert_eq!(status["analyzed"], 0);
    assert_eq!(inner.lock().lib.lists.len(), 1);
}

#[tokio::test]
async fn blocked_library_keeps_the_result_and_reports_failure_until_retry() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    let path = dir.path().join("playlists.json");
    let pid = inner.lock().lib.active.clone();
    {
        let mut e = inner.lock();
        e.lib.add(
            &pid,
            vec![
                json!({"url":"https://unknown.invalid/1"}),
                json!({"url":"https://unknown.invalid/2"}),
            ],
        );
        e.harmonic.source = Arc::downgrade(&e.lib.get(&pid).unwrap().tracks);
        let known = Profile {
            bpm: Some(120),
            intro: Some(4),
            ..Default::default()
        };
        e.harmonic.measurements = Arc::new(vec![known, known]);
        std::fs::rename(&path, dir.path().join("previous.json")).unwrap();
        std::fs::create_dir(&path).unwrap();
        e.harmonic_start(inner.clone(), &pid);
    }
    let status = finished(inner).await;
    assert_eq!(status["state"], "error");
    assert!(status["error"].is_string());
    let output = status["result_pid"].as_str().unwrap();
    let mut e = inner.lock();
    assert_eq!(e.lib.get(output).unwrap().tracks.len(), 2);
    assert!(e.lib.can_retry());
    assert!(e.harmonic_start(inner.clone(), &pid)["error"].is_string());
    std::fs::remove_dir(&path).unwrap();
    e.lib.retry_save();
    assert_eq!(e.harmonic_status()["state"], "done");
    assert_eq!(
        Library::load(dir.path()).get(output).unwrap().tracks.len(),
        2
    );
}

#[tokio::test]
async fn shutdown_cancels_analysis_waiting_for_the_shared_ffmpeg_slot() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    let cache = inner.lock().cache.clone();
    let mut slots = Vec::new();
    for _ in 0..*crate::media::ANALYSIS_SLOTS {
        slots.push(cache.analysis_slot().await);
    }
    {
        let mut e = inner.lock();
        let pid = e.lib.active.clone();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        e.lib.add(
            &pid,
            vec![
                json!({"url":"http://127.0.0.1:0/a.wav"}),
                json!({"url":"http://127.0.0.1:0/b.wav"}),
            ],
        );
        e.harmonic_start(inner.clone(), &pid);
    }
    tokio::task::yield_now().await;
    assert_eq!(inner.lock().harmonic_status()["processed"], 0);
    inner.lock().stop_harmonic();
    drop(slots);
    tokio::task::yield_now().await;
    assert_eq!(inner.lock().harmonic_status()["state"], "cancelled");
    assert_eq!(inner.lock().lib.lists.len(), 1);
}

#[test]
fn estimates_use_only_new_work_and_count_down_between_completions() {
    let start = Instant::now();
    let mut job = Job::default();
    job.state = "running";
    job.total = 424;
    job.processed = 24;
    assert_eq!(job.remaining(start), None);
    let after = start + Duration::from_secs(8);
    job.processed += 8;
    job.estimate(start, after, 8);
    assert_eq!(job.remaining(after), Some(392));
    assert_eq!(job.remaining(after + Duration::from_secs(5)), Some(387));
    job.state = "cancelled";
    assert_eq!(job.remaining(after), None);
    job.state = "running";
    job.processed = job.total;
    assert_eq!(job.remaining(after), None);
}

fn wav(pcm: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::from(b"RIFF".as_slice());
    bytes.extend((36 + pcm.len() as u32).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes()); // signed PCM
    bytes.extend(1u16.to_le_bytes()); // mono
    bytes.extend(8000u32.to_le_bytes());
    bytes.extend(16000u32.to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend((pcm.len() as u32).to_le_bytes());
    bytes.extend(pcm);
    bytes
}

#[tokio::test]
#[ignore = "Measures concurrent playlist analysis using delayed loopback WAV responses."]
async fn bounded_analysis_keeps_track_order_and_reuses_finished_work() {
    use axum::{Router, routing::get};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    let data = wav(&synthetic([261.63, 329.63, 392.], 120, 0, 0));
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let hits = Arc::new(AtomicUsize::new(0));
    let server = Router::new().route(
        "/{name}",
        get({
            let (peak, hits) = (peak.clone(), hits.clone());
            move |axum::extract::Path(name): axum::extract::Path<String>| {
                let (active, peak, hits) = (active.clone(), peak.clone(), hits.clone());
                let bytes = data.clone();
                async move {
                    hits.fetch_add(1, SeqCst);
                    peak.fetch_max(active.fetch_add(1, SeqCst) + 1, SeqCst);
                    sleep(Duration::from_millis(if name == "0.wav" {
                        180
                    } else {
                        100
                    }))
                    .await;
                    active.fetch_sub(1, SeqCst);
                    bytes
                }
            }
        }),
    );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    let pid = inner.lock().lib.active.clone();
    let count = std::env::var("CP_PLAYER_MIX_SAMPLES")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(12)
        .clamp(12, 1000);
    let songs = (0..count)
        .map(|id| json!({"url":format!("http://{addr}/{id}.wav"),"title":id}))
        .collect();
    let started = Instant::now();
    {
        let mut e = inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        assert_eq!(e.lib.add(&pid, songs), count);
        e.harmonic_start(inner.clone(), &pid);
    }
    let estimate = timeout(Duration::from_secs(12), async {
        loop {
            let status = inner.lock().harmonic_status();
            if status["processed"].as_u64().unwrap() >= 4 {
                break status;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(estimate["eta_seconds"].as_u64().is_some_and(|s| s > 0));
    eprintln!(
        "after {} tracks: predicted {} s remaining",
        estimate["processed"], estimate["eta_seconds"]
    );
    let result = finished(inner).await;
    eprintln!(
        "cold {count} tracks: {:?}, peak {}, {} requests",
        started.elapsed(),
        peak.load(SeqCst),
        hits.load(SeqCst)
    );
    assert_eq!(result["analyzed"], count, "{result}");
    let output = result["result_pid"].as_str().unwrap();
    let tracks = inner.lock().lib.get(output).unwrap().tracks.clone();
    assert!(tracks.iter().enumerate().all(|(i, t)| t["title"] == i));
    assert!((2..=*crate::media::ANALYSIS_SLOTS).contains(&peak.load(SeqCst)));
    assert_eq!(hits.load(SeqCst), count);
    let requests = hits.load(SeqCst);
    let started = Instant::now();
    inner.lock().harmonic_off(&pid);
    inner.lock().harmonic_start(inner.clone(), &pid);
    assert_eq!(finished(inner).await["analyzed"], count);
    eprintln!("repeat: {:?}", started.elapsed());
    assert_eq!(hits.load(SeqCst), requests);
    assert_eq!(output, pid);
    inner.lock().harmonic_off(&pid);
    Library::flush_pending(inner).await;
    assert_eq!(inner.lock().lib.lists.len(), 1);
    task.abort();
    let (fresh, _) = crate::App::new(dir.path());
    let started = Instant::now();
    fresh.inner.lock().harmonic_start(fresh.inner.clone(), &pid);
    let result = finished(&fresh.inner).await;
    assert_eq!(result["analyzed"], count, "{result}");
    eprintln!("after restart: {:?}", started.elapsed());
    assert_eq!(hits.load(SeqCst), requests);
}

#[tokio::test]
#[ignore = "Uses two synthetic loopback WAV files."]
async fn analyzes_synthetic_files_and_reorders_only_the_source_playlist() {
    use axum::{Router, routing::get};
    let c = wav(&synthetic([261.63, 329.63, 392.00], 120, 2, 3));
    let a = wav(&synthetic([220., 261.63, 329.63], 100, 1, 0));
    let (release, gate) = tokio::sync::watch::channel(false);
    let server = Router::new()
        .route(
            "/a.wav",
            get(move || {
                let mut gate = gate.clone();
                let a = a.clone();
                async move {
                    gate.wait_for(|ready| *ready).await.unwrap();
                    a
                }
            }),
        )
        .route("/c.wav", get(move || async move { c }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    let inner = &app.inner;
    let pid = inner.lock().lib.active.clone();
    let tracks = vec![
        json!({"url":format!("http://{addr}/c.wav"),"title":"C"}),
        json!({"url":"https://unknown.invalid/","title":"?"}),
        json!({"url":format!("http://{addr}/a.wav"),"title":"A"}),
    ];
    {
        let mut e = inner.lock();
        e.s["music_sites"] = json!(["127.0.0.1"]);
        assert_eq!(e.lib.add(&pid, tracks.clone()), 3);
        let order = e.entry(
            Origin::Order("purchase".into()),
            json!({"url":"https://example.test/paid"}),
            "Viewer".into(),
        );
        e.orders.push_back(order);
        assert_eq!(e.harmonic_start(inner.clone(), &pid)["state"], "running");
    }
    // Cancel with one completed track, one unsupported track and one
    // outstanding request. A restart must reuse only the valid profile.
    timeout(Duration::from_secs(8), async {
        while inner.lock().harmonic.analyzed == 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    {
        let mut e = inner.lock();
        let job = e.harmonic.id;
        assert_eq!(e.harmonic_cancel(job)["state"], "cancelled");
        assert_eq!(e.lib.lists.len(), 1);
        let resumed = e.harmonic_start(inner.clone(), &pid);
        assert_eq!(resumed["processed"], 1);
        assert_eq!(resumed["analyzed"], 1);
        assert!(resumed["eta_seconds"].is_null());
        assert_eq!(e.harmonic_cancel(job)["state"], "running");
    }
    release.send_replace(true);
    let result = finished(inner).await;
    task.abort();
    assert_eq!(result["state"], "done", "{result}");
    assert_eq!(result["processed"], 3);
    assert_eq!(result["analyzed"], 2);
    let output = result["result_pid"].as_str().unwrap();
    assert_eq!(output, pid);
    {
        let e = inner.lock();
        assert_eq!(e.lib.active, pid);
        assert_eq!(e.lib.lists.len(), 1);
        assert!(e.lib.get(&pid).unwrap().smart_mix());
        assert_eq!(e.orders.len(), 1);
        assert_eq!(e.orders[0].user, "Viewer");
        let new = &e.lib.get(output).unwrap().tracks;
        assert_eq!(new[0]["title"], "C");
        assert_eq!(new[0]["mix_key"], "8B");
        assert_eq!(new[0]["mix_bpm"], 120);
        assert_eq!(new[1]["title"], "A");
        assert_eq!(new[1]["mix_key"], "8A");
        assert_eq!(new[1]["mix_bpm"], 100);
        assert_eq!(new[2], tracks[1]);
    }
    assert!(Library::load(dir.path()).get(output).unwrap().smart_mix());
    inner.lock().harmonic_off(&pid);
    assert_eq!(inner.lock().harmonic_status()["state"], "idle");
    assert!(
        inner
            .lock()
            .lib
            .get(&pid)
            .unwrap()
            .tracks
            .iter()
            .zip(&tracks)
            .all(|(row, src)| row["url"] == src["url"])
    );
    // Repeat against the same snapshot with the HTTP server gone.
    inner.lock().harmonic_start(inner.clone(), &pid);
    assert_eq!(finished(inner).await["state"], "done");
}

#[tokio::test]
#[ignore = "Uses bundled FFmpeg and a cached synthetic 57 second recording."]
async fn offline_cache_analyzes_separate_head_and_tail_windows() {
    use axum::{Router, routing::get};
    let notes = [261.63, 329.63, 392.00];
    let mut pcm = synthetic(notes, 120, 2, 0);
    pcm.extend(vec![0; 28 * 16000]);
    pcm.extend(synthetic(notes, 120, 0, 3));
    let data = wav(&pcm);
    let server = Router::new().route("/song.wav", get(move || async move { data }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let page = format!("http://{}/song.wav", socket.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());
    let (_, head) = timeout(
        Duration::from_secs(8),
        music::direct::sample(&page, "", "wav"),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(head.len(), 24 * 16000);
    assert_eq!(&head, &pcm[..24 * 16000]);
    let track = music::direct::playlist(&page, &json!({"music_sites":["127.0.0.1"]}))
        .await
        .unwrap();
    let key = url_key(&page);
    cache.fetch(key.clone(), Arc::new(track), 57., false);
    timeout(Duration::from_secs(8), cache.wait_for_file(&key))
        .await
        .unwrap();
    task.abort();
    let profile = scan(
        &cache,
        &ranges::Pool::default(),
        &json!({"url":page}),
        &json!({}),
    )
    .await
    .unwrap();
    assert_eq!(profile.bpm, Some(120));
    assert_eq!(profile.key, Some((8, 'B')));
    assert_eq!(profile.intro, Some(20));
    assert_eq!(profile.outro, Some(34));
}
