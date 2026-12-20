use super::*;
use tokio::net::TcpListener;

fn video() -> Value {
    json!({"baseWidth":1920,"baseHeight":1080})
}
fn item(x: i32, y: i32) -> Value {
    json!({"sourceWidth":500,"sourceHeight":440,"positionX":x,"positionY":y,"scaleX":1,"scaleY":1,
    "alignment":5,"boundsType":"OBS_BOUNDS_NONE","rotation":0})
}

#[test]
fn canvas_edges_and_cropped_source() {
    for (x, ax) in [(0, 0.), (710, 0.5), (1420, 1.)] {
        for (y, ay) in [(0, 0.), (320, 0.5), (640, 1.)] {
            let view = placement(&video(), &item(x, y)).unwrap();
            assert_eq!(view["x"], json!([0., 1., ax]));
            assert_eq!(view["y"], json!([0., 1., ay]));
        }
    }
    let mut t = item(1920, 1080);
    t["alignment"] = json!(10);
    t["scaleX"] = json!(0.5);
    t["cropLeft"] = json!(100);
    assert_eq!(placement(&video(), &t).unwrap()["x"], json!([0.2, 0.8, 1.]));
    assert_eq!(
        placement(&video(), &item(-100, 0)).unwrap()["x"],
        json!([0.2, 0.8, 0.])
    );
    assert_eq!(
        placement(&video(), &item(100, 860)).unwrap()["y"],
        json!([0., 0.5, 1.])
    );
    assert!(placement(&video(), &item(2220, 0)).is_none());
    for (key, value) in [
        ("rotation", json!(30)),
        ("scaleY", json!(-1)),
        ("boundsType", json!("OBS_BOUNDS_STRETCH")),
    ] {
        let mut t = item(0, 0);
        t[key] = value;
        assert!(placement(&video(), &t).is_none());
    }
}

#[test]
fn match_only_the_local_viewer_and_ignore_duplicates() {
    assert_eq!(
        widget_slot("http://localhost:8735/widget?scale=2", 8735),
        Some("2")
    );
    for addr in [
        "http://localhost:8736/widget",
        "http://127.0.0.1:8735/panel",
        "http://example.test:8735/widget",
    ] {
        assert!(widget_slot(addr, 8735).is_none());
    }
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = crate::App::new(dir.path());
    app.inner.lock().s["obs_canvas"] = json!(true);
    let mut scene = Scene {
        name: "Live".into(),
        video: video(),
        sources: vec![("1", json!(2), item(50, 600)), ("1", json!(3), item(0, 0))],
    };
    scene.publish(&app.inner);
    assert!(app.inner.lock().obs.views.is_null());
    assert_eq!(app.inner.lock().obs.status, "multiple");
    scene.sources[0].0 = "2";
    scene.publish(&app.inner);
    assert_eq!(app.inner.lock().obs.views["2"]["y"][2], 1.);
    assert_eq!(app.inner.lock().obs.views["1"]["y"][2], 0.);
}

#[tokio::test]
async fn read_only_obs_session_follows_moves_and_scene_switches() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, _) = crate::App::new(dir.path());
    let shared = app.inner.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    {
        let mut e = shared.lock();
        e.s["obs_canvas"] = json!(true);
        e.s["obs_port"] = json!(listener.local_addr()?.port());
        vault::write(&credential(&e), &json!("demo-pass"))?;
    }
    let task = tokio::spawn(run(shared.clone()));
    let (socket, _) = timeout(Duration::from_secs(3), listener.accept()).await??;
    let mut obs = Obs {
        ws: tokio_tungstenite::accept_async(MaybeTlsStream::Plain(socket)).await?,
        refresh: false,
    };
    obs.send(json!({"op":0,"d":{"rpcVersion":1,"authentication":{"salt":"salt","challenge":"challenge"}}})).await?;
    let identify = obs.read().await?;
    assert_eq!(
        identify["d"]["authentication"],
        "X65lvKzn1seNSiwUc0SPUe1Bis7jx0QL6ohf8EviJdY="
    );
    assert_ne!(
        identify["d"]["eventSubscriptions"].as_u64().unwrap() & (1 << 19),
        0
    );
    obs.send(json!({"op":2,"d":{"negotiatedRpcVersion":1}}))
        .await?;
    for (req, data) in [
        ("GetVideoSettings", video()),
        (
            "GetCurrentProgramScene",
            json!({"currentProgramSceneName":"Live"}),
        ),
        (
            "GetSceneItemList",
            json!({"sceneItems":[{"sourceName":"private","inputKind":"browser_source","sceneItemId":7,"sceneItemTransform":item(0,0)}]}),
        ),
        (
            "GetInputSettings",
            json!({"inputSettings":{"url":"http://127.0.0.1:8735/widget"}}),
        ),
    ] {
        let r = timeout(Duration::from_secs(2), obs.read()).await??;
        assert_eq!(r["d"]["requestType"], req);
        obs.send(json!({"op":7,"d":{"requestId":r["d"]["requestId"],"requestStatus":{"result":true},"responseData":data}})).await?;
    }
    for (x, y, want) in [(0, 0, 0.), (1420, 640, 1.)] {
        obs.send(json!({"op":5,"d":{"eventType":"SceneItemTransformChanged","eventData":{"sceneName":"Live","sceneItemId":7,"sceneItemTransform":item(x,y)}}})).await?;
        timeout(Duration::from_secs(2), async {
            while shared.lock().obs.views["1"]["x"][2] != want {
                sleep(Duration::from_millis(10)).await
            }
        })
        .await?;
        let state = shared.lock().widget_snapshot();
        assert_eq!(state["canvas"]["1"]["y"][2], want);
        assert!(!state.to_string().contains("private"));
    }
    obs.send(json!({"op":5,"d":{"eventType":"CurrentProgramSceneChanged"}}))
        .await?;
    assert_eq!(
        timeout(Duration::from_secs(2), obs.read()).await??["d"]["requestType"],
        "GetVideoSettings"
    );
    task.abort();
    Ok(())
}
