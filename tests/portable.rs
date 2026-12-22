//! Smoke-test the actual Windows distribution using no installed media tools.
#![cfg(windows)]
use anyhow::{Context, Result, ensure};
use axum::{Router, routing::get};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};
use tokio::{
    net::TcpListener,
    process::Command,
    time::{sleep, timeout},
};
use windows_sys::{Win32::UI::WindowsAndMessaging::*, core::w};

fn close_tray(pid: u32) -> Result<()> {
    // Limit WM_CLOSE to the test process and the Luma window class.
    unsafe {
        let mut window = std::ptr::null_mut();
        loop {
            window = FindWindowExW(
                std::ptr::null_mut(),
                window,
                w!("Luma_Tray"),
                std::ptr::null(),
            );
            ensure!(!window.is_null(), "test tray window not found");
            let mut owner = 0;
            GetWindowThreadProcessId(window, &mut owner);
            if owner == pid {
                ensure!(
                    PostMessageW(window, WM_CLOSE, 0, 0) != 0,
                    "cannot close test tray"
                );
                return Ok(());
            }
        }
    }
}

#[tokio::test]
#[ignore = "Run build.bat first. Requires Windows Explorer and an audio output."]
async fn portable_with_bundled_tools() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let zip = Path::new(env!("CARGO_MANIFEST_DIR")).join(concat!(
        "dist/Luma_Portable_",
        env!("CARGO_PKG_VERSION"),
        ".zip"
    ));
    let extract = Command::new("tar.exe")
        .arg("-xf")
        .arg(zip)
        .arg("-C")
        .arg(dir.path())
        .output()
        .await?;
    ensure!(
        extract.status.success(),
        "{}",
        String::from_utf8_lossy(&extract.stderr)
    );
    let root = dir.path().join("Luma");
    ensure!(root.join("luma.exe").is_file(), "missing luma.exe");
    ensure!(
        !dir.path().join("CP_Player").exists() && !root.join("CP_Player.exe").exists(),
        "legacy distribution files in the portable archive"
    );
    let guide = fs::read_to_string(root.join("Гайд.html"))?;
    ensure!(
        guide.contains("luma.exe") && !guide.contains("CP_Player.exe"),
        "guide uses a different executable name"
    );
    ensure!(
        guide == include_str!("../guide/Гайд.html"),
        "packaged guide differs from the offline guide"
    );
    let source = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/sample.mp4", source.local_addr()?);
    let sample = Command::new(root.join("tools/ffmpeg.exe"))
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=size=64x64:rate=5",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100",
            "-t",
            "10",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
        ])
        .arg(root.join("sample.mp4"))
        .output()
        .await?;
    ensure!(
        sample.status.success(),
        "{}",
        String::from_utf8_lossy(&sample.stderr)
    );
    let video = fs::read(root.join("sample.mp4"))?;
    let routes = Router::new().route(
        "/sample.mp4",
        get(async move || ([("content-type", "video/mp4")], video)),
    );
    let server = tokio::spawn(async move { axum::serve(source, routes).await });
    let reserve = TcpListener::bind("127.0.0.1:0").await?;
    let port = reserve.local_addr()?.port();
    let base = format!("http://127.0.0.1:{port}");
    fs::write(
        root.join("player.json"),
        json!({"port":port,"volume_self":0.0,"widget_mode":"clip"}).to_string(),
    )?;
    // A saved playlist can still play a local recording. New imports
    // must reject unlisted domains even when the file is on loopback.
    fs::write(
        root.join("playlists.json"),
        json!({"active":"1","lists":[{"id":"1","name":"Fixture","tracks":[
            {"url":url,"title":"sample"}
        ]}]})
        .to_string(),
    )?;
    // Suppress first-run browser launch. An empty Client ID disables Twitch.
    fs::write(
        root.join("player_token.json"),
        br#"{"access_token":"local-test"}"#,
    )?;
    drop(reserve);
    let mut child = Command::new(root.join("luma.exe"))
        .current_dir(&root)
        .env("PATH", r"C:\Windows\System32;C:\Windows")
        .kill_on_drop(true)
        .spawn()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()?;
    let get = |path: &str| client.get(format!("{base}/{path}"));
    let cmd = |data: Value| {
        client
            .post(format!("{base}/api/cmd"))
            .header("X-Luma", "1")
            .json(&data)
    };
    timeout(Duration::from_secs(10), async {
        while get("api/state").send().await.is_err() {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .context("portable did not start")?;
    let icon = get("icon.png").send().await?.error_for_status()?;
    ensure!(icon.headers()["content-type"] == "image/png");
    ensure!(icon.bytes().await?.as_ref() == include_bytes!("../web/icon.png"));
    let panel = include_str!("../web/panel.html");
    ensure!(panel.contains(r#"class="logo" src="icon.png""#));
    ensure!(panel.contains(r#"rel="icon""#) && panel.contains(r#"href="icon.png""#));
    for (page, original) in [
        ("panel", &include_bytes!("../web/panel.html")[..]),
        ("widget", &include_bytes!("../web/widget.html")[..]),
    ] {
        let content = get(page).send().await?.bytes().await?;
        ensure!(content.as_ref() == original, "{page} bytes differ");
    }
    let scripts = get("widget-themes.js").send().await?.text().await?;
    ensure!(scripts.contains("class MusicMeter"));
    let initial = get("api/state").send().await?.json::<Value>().await?;
    ensure!(initial["music_glow"] == false);
    let add = cmd(json!({"cmd":"pl_add","url":url}))
        .send()
        .await?
        .json::<Value>()
        .await?;
    ensure!(
        add["ok"] == false
            && add["error"]
                .as_str()
                .is_some_and(|s| s.contains("127.0.0.1")),
        "{add}"
    );
    let now = timeout(Duration::from_secs(25), async {
        loop {
            let state = get("api/state").send().await?.json::<Value>().await?;
            ensure!(state["notices"] == json!([]), "{state}");
            if state["now"]["playing"] == true
                && state["now"]["elapsed"].as_f64().unwrap_or_default() > 0.3
            {
                break Ok::<_, anyhow::Error>(state["now"].clone());
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .context("no playback from portable build")??;
    let levels = get("api/levels").send().await?.json::<Vec<f32>>().await?;
    ensure!(
        levels.len() == 5 && levels.iter().any(|v| *v > -80.),
        "{levels:?}"
    );
    let stereo = get("api/levels?stereo=true")
        .send()
        .await?
        .json::<Vec<f32>>()
        .await?;
    ensure!(
        stereo.len() == 7 && stereo[5..].iter().any(|v| *v > -80.),
        "{stereo:?}"
    );
    // The dock receives live samples on its existing stream, including
    // when the local output is muted. HTTP chunks may split an SSE event.
    let mut dock = get("api/updates?stereo=true")
        .send()
        .await?
        .error_for_status()?;
    let frame = timeout(Duration::from_secs(2), async {
        let mut bytes = Vec::new();
        while let Some(chunk) = dock.chunk().await? {
            bytes.extend_from_slice(&chunk);
            let text = String::from_utf8_lossy(&bytes);
            if let Some((_, tail)) = text.split_once("event: levels\ndata: ")
                && let Some((json, _)) = tail.split_once('\n')
            {
                return Ok::<Vec<f32>, anyhow::Error>(serde_json::from_str(json)?);
            }
        }
        anyhow::bail!("dock stream ended before the first sound sample")
    })
    .await
    .context("no live audio levels in the dock")??;
    ensure!(
        frame.len() == 7 && frame[5..].iter().all(|v| *v > -80.),
        "{frame:?}"
    );
    drop(dock);
    ensure!(now["clip"] == true, "{now}");
    for seek in [0., 4.5] {
        let clip = get(&format!("clip?eid={}&t={seek}", now["eid"]))
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        ensure!(
            clip.len() > 500 && &clip[4..8] == b"ftyp",
            "invalid OBS clip"
        );
        if seek > 0. {
            // The test video has only one keyframe. Without an edit list,
            // Chromium presents that first frame instead of the seek point.
            ensure!(
                clip.windows(4).any(|tag| tag == b"elst"),
                "missing edit list for a seek between keyframes"
            );
        }
    }
    // Auto should buffer enough of this ten-second clip to survive a brief
    // upstream pause. A four-second burst took six seconds to finish.
    let auto = cmd(json!({"cmd":"widget","mode":"auto"}))
        .send()
        .await?
        .json::<Value>()
        .await?;
    ensure!(auto["ok"] == true, "{auto}");
    let stream = get(&format!("clip?eid={}", now["eid"]))
        .send()
        .await?
        .error_for_status()?;
    let bytes = timeout(Duration::from_secs(4), stream.bytes())
        .await
        .context("Auto clip read-ahead is too short")??;
    ensure!(
        bytes.windows(4).any(|tag| tag == b"mfra"),
        "incomplete Auto clip"
    );
    for action in [json!({"cmd":"pause"}), json!({"cmd":"seek","t":4.5})] {
        cmd(action).send().await?.error_for_status()?;
    }
    let paused = get("api/state").send().await?.json::<Value>().await?;
    ensure!(
        paused["paused"] == true && paused["now"]["elapsed"] == 4.5,
        "{paused}"
    );
    cmd(json!({"cmd":"pause"}))
        .send()
        .await?
        .error_for_status()?;
    sleep(Duration::from_millis(900)).await;
    let playing = get("api/state").send().await?.json::<Value>().await?;
    ensure!(
        playing["now"]["playing"] == true
            && playing["now"]["eid"] == now["eid"]
            && playing["now"]["elapsed"].as_f64().unwrap_or_default() > 4.5,
        "{playing}"
    );
    close_tray(child.id().context("test process closed")?)?;
    ensure!(
        timeout(Duration::from_secs(5), child.wait())
            .await??
            .success()
    );
    server.abort();
    Ok(())
}
