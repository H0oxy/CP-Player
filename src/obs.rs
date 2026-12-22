//! Optional, read-only obs-websocket v5 client. One connection per player.
#[cfg(test)]
mod tests;
use crate::{Shared, engine::Engine, vault};
use anyhow::{Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use ring::digest::{SHA256, digest};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    sync::Notify,
    time::{Instant, sleep, timeout},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

#[derive(Default)]
pub struct Canvas {
    pub changed: Arc<Notify>,
    pub status: &'static str,
    pub views: Value,
    pub bridge: Value,
    pub removal: Option<crate::bridge::Removal>,
}

pub fn credential(e: &Engine) -> PathBuf {
    e.dir
        .join(e.s["obs_port"].to_string())
        .join("obs-websocket")
}

fn publish(shared: &Shared, status: &'static str, views: Value) {
    let mut e = shared.lock();
    if e.s["obs_canvas"] == true && (e.obs.status != status || e.obs.views != views) {
        e.obs.status = status;
        e.obs.views = views;
        e.events.state_changed();
    }
}

pub async fn run(shared: Shared) {
    let signal = shared.lock().obs.changed.clone();
    #[cfg(all(windows, not(test)))]
    let mut offline_since = None;
    #[cfg(all(windows, not(test)))]
    let mut checked = false;
    loop {
        let using_bridge = {
            let mut e = shared.lock();
            if e.obs.removal.is_some() {
                crate::bridge::poll_removal(&mut e);
            }
            if e.s["obs_bridge"] == true {
                crate::bridge::sync(&mut e);
                // Allow a running OBS to answer the first heartbeat. After
                // shutdown Windows also needs a moment to release the DLL.
                #[cfg(all(windows, not(test)))]
                if !checked {
                    if e.obs.removal.is_some() || e.obs.bridge["online"] != false {
                        offline_since = None;
                    } else if offline_since
                        .get_or_insert_with(std::time::Instant::now)
                        .elapsed()
                        >= Duration::from_secs(1)
                    {
                        checked = true;
                        crate::bridge::upgrade(&mut e);
                    }
                }
            }
            if e.s["obs_bridge"] != true {
                e.observe_broadcast(None);
            }
            e.s["obs_bridge"] == true || e.obs.removal.is_some()
        };
        if using_bridge {
            tokio::select! {
                _=signal.notified()=>{},
                _=sleep(Duration::from_millis(75))=>{}
            }
            continue;
        }
        let config = {
            let e = shared.lock();
            (e.s["obs_canvas"] == true).then(|| {
                (
                    e.s["obs_port"].as_u64().unwrap_or(4455),
                    e.s["port"].as_u64().unwrap_or(8735),
                    credential(&e),
                )
            })
        };
        let Some((port, player, key)) = config else {
            signal.notified().await;
            continue;
        };
        let mut status = "offline";
        tokio::select! {
            biased;
            _ = signal.notified() => continue,
            _ = session(&shared, port, player, key, &mut status) => {}
        }
        publish(&shared, status, Value::Null);
        if matches!(status, "rejected" | "password") {
            // Wait for user input instead of repeatedly attempting an invalid login.
            signal.notified().await;
        } else {
            tokio::select! {
                _ = signal.notified()=>{},
                _ = sleep(Duration::from_secs(4))=>{}
            }
        }
    }
}

struct Obs {
    ws: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
    refresh: bool,
}
impl Obs {
    async fn read(&mut self) -> Result<Value> {
        loop {
            match self.ws.next().await {
                Some(Ok(Message::Text(text))) => return Ok(serde_json::from_str(&text)?),
                Some(Ok(Message::Ping(_))) => self.ws.flush().await?,
                Some(Ok(Message::Pong(_))) => (),
                Some(Ok(Message::Close(Some(c)))) if u16::from(c.code) == 4009 => bail!("rejected"),
                _ => bail!("closed"),
            }
        }
    }

    async fn send(&mut self, data: Value) -> Result<()> {
        self.ws.send(Message::Text(data.to_string().into())).await?;
        Ok(())
    }

    async fn request(&mut self, name: &str, data: Value) -> Result<Value> {
        self.send(json!({"op":6,"d":{"requestType":name,"requestId":name,"requestData":data}}))
            .await?;
        loop {
            let mut r = self.read().await?;
            if r["op"] == 5 {
                self.refresh |= relevant(&r["d"]);
                continue;
            }
            ensure!(
                r["op"] == 7
                    && r["d"]["requestId"] == name
                    && r["d"]["requestStatus"]["result"] == true
            );
            return Ok(r["d"]["responseData"].take());
        }
    }
    async fn scan(&mut self, player: u64) -> Result<Scene> {
        self.refresh = false;
        let video = self.request("GetVideoSettings", json!({})).await?;
        let current = self.request("GetCurrentProgramScene", json!({})).await?;
        let name = current["currentProgramSceneName"]
            .as_str()
            .or_else(|| current["sceneName"].as_str())
            .ok_or_else(|| anyhow::anyhow!("scene"))?;
        let items = self
            .request("GetSceneItemList", json!({"sceneName":name}))
            .await?;
        let mut scene = Scene {
            name: name.to_owned(),
            video,
            sources: Vec::new(),
        };
        for item in items["sceneItems"].as_array().into_iter().flatten() {
            if item["inputKind"] != "browser_source" || item["sceneItemEnabled"] == false {
                continue;
            }
            let input = self
                .request("GetInputSettings", json!({"inputName":item["sourceName"]}))
                .await?;
            let props = &input["inputSettings"];
            if props["is_local_file"] == true {
                continue;
            }
            if let Some(slot) = widget_slot(props["url"].as_str().unwrap_or_default(), player) {
                scene.sources.push((
                    slot,
                    item["sceneItemId"].clone(),
                    item["sceneItemTransform"].clone(),
                ));
            }
        }
        Ok(scene)
    }
}

fn widget_slot(raw: &str, port: u64) -> Option<&'static str> {
    let u = url::Url::parse(raw).ok()?;
    (u.scheme() == "http"
        && matches!(u.host_str(), Some("localhost" | "127.0.0.1"))
        && u.port_or_known_default().map(u64::from) == Some(port)
        && u.path() == "/widget")
        .then(|| {
            if u.query_pairs().any(|(k, v)| k == "scale" && v == "2") {
                "2"
            } else {
                "1"
            }
        })
}

fn relevant(event: &Value) -> bool {
    matches!(
        event["eventType"].as_str(),
        Some(
            "CurrentProgramSceneChanged"
                | "SceneItemCreated"
                | "SceneItemRemoved"
                | "SceneItemEnableStateChanged"
                | "InputSettingsChanged"
                | "SceneNameChanged"
                | "SceneItemTransformChanged"
                | "CurrentSceneCollectionChanged"
        )
    )
}

fn login(pass: &str, salt: &str, challenge: &str) -> String {
    let hash = |data: String| STANDARD.encode(digest(&SHA256, data.as_bytes()).as_ref());
    hash(hash(format!("{pass}{salt}")) + challenge)
}

async fn session(
    shared: &Shared,
    port: u64,
    player: u64,
    key: PathBuf,
    status: &mut &'static str,
) -> Result<()> {
    let mut obs = timeout(Duration::from_secs(5), async {
        let (ws, _) = connect_async(format!("ws://127.0.0.1:{port}")).await?;
        let mut obs = Obs { ws, refresh: false };
        let hello = obs.read().await?;
        ensure!(hello["op"] == 0);
        // General, config, scenes, inputs, scene items and transform events.
        let mut identify = json!({"rpcVersion":1,"eventSubscriptions":1|2|4|8|128|(1<<19)});
        let auth = &hello["d"]["authentication"];
        if !auth.is_null() {
            let password = tokio::task::spawn_blocking(move || vault::read(&key)).await??;
            let Some(pass) = password.as_ref().and_then(Value::as_str) else {
                *status = "password";
                bail!("password")
            };
            identify["authentication"] = json!(login(
                pass,
                auth["salt"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("missing salt"))?,
                auth["challenge"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("missing challenge"))?
            ));
        }
        obs.send(json!({"op":1,"d":identify})).await?;
        let reply = obs.read().await.inspect_err(|e| {
            if e.to_string() == "rejected" {
                *status = "rejected"
            }
        })?;
        ensure!(reply["op"] == 2);
        Ok::<_, anyhow::Error>(obs)
    })
    .await??;
    loop {
        let mut scene = timeout(Duration::from_secs(5), obs.scan(player)).await??;
        scene.publish(shared);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !obs.refresh {
            let Ok(event) = tokio::time::timeout_at(deadline, obs.read()).await else {
                break;
            };
            let event = event?;
            let d = &event["d"];
            if event["op"] != 5 || !relevant(d) {
                continue;
            }
            if d["eventType"] != "SceneItemTransformChanged" {
                break;
            }
            let info = &d["eventData"];
            if info["sceneName"] == scene.name
                && let Some((_, _, t)) = scene
                    .sources
                    .iter_mut()
                    .find(|(_, id, _)| *id == info["sceneItemId"])
            {
                *t = info["sceneItemTransform"].clone();
                scene.publish(shared);
            }
        }
        sleep(Duration::from_millis(90)).await;
    }
}

struct Scene {
    name: String,
    video: Value,
    sources: Vec<(&'static str, Value, Value)>,
}
impl Scene {
    fn publish(&self, shared: &Shared) {
        let mut views = Value::Null;
        let mut status = "missing";
        for (slot, _, t) in &self.sources {
            if self.sources.iter().filter(|(k, _, _)| k == slot).count() > 1 {
                status = "multiple";
            } else if let Some(view) = placement(&self.video, t) {
                views[*slot] = view;
                if status == "missing" {
                    status = "ready"
                }
            } else {
                status = "unsupported"
            }
        }
        publish(shared, status, views);
    }
}

// Return only a normalized visible rectangle and two anchor fractions.
// OBS position refers to the aligned point of the cropped, scaled item.
fn placement(video: &Value, t: &Value) -> Option<Value> {
    if t["rotation"].as_f64().unwrap_or(0.) != 0.
        || !matches!(t["boundsType"].as_str(), None | Some("OBS_BOUNDS_NONE"))
    {
        return None;
    }
    let alignment = t["alignment"].as_u64()?;
    let axis = |dim: &str, pos: &str, scale: &str, start: &str, end: &str, bits: u64| {
        let size = t[format!("source{dim}")].as_f64()?;
        let canvas = video[format!("base{dim}")].as_f64()?;
        let factor = t[scale].as_f64()?;
        let first = t[start].as_f64().unwrap_or(0.);
        let last = t[end].as_f64().unwrap_or(0.);
        let span = (size - first - last) * factor;
        if first < 0. || last < 0. || factor <= 0. || canvas <= 0. || span <= 0. {
            return None;
        }
        let origin = t[pos].as_f64()?
            - span
                * match bits & 3 {
                    1 => 0.,
                    2 => 1.,
                    _ => 0.5,
                };
        let lo = origin.max(0.);
        let hi = (origin + span).min(canvas);
        if hi <= lo {
            return None;
        }
        let center = (lo + hi) * 0.5 / canvas;
        let anchor = if center < 0.35 {
            0.
        } else if center > 0.65 {
            1.
        } else {
            0.5
        };
        Some(json!([
            (first + (lo - origin) / factor) / size,
            (hi - lo) / factor / size,
            anchor
        ]))
    };
    Some(json!({
        "x":axis("Width","positionX","scaleX","cropLeft","cropRight",alignment)?,
        "y":axis("Height","positionY","scaleY","cropTop","cropBottom",alignment>>2)?
    }))
}
