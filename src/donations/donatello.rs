//! Donatello's widget uses Engine.IO v4 with the default Socket.IO namespace.
//! A socket event can only wake the authenticated reader, never create a payment.
use super::{
    live,
    poll::{self, Failure},
};
use anyhow::{Context, Result, ensure};
use futures_util::SinkExt;
use regex::Regex;
use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;
use std::{sync::LazyLock, time::Duration};
use tokio::{
    sync::watch,
    time::{Instant, sleep, timeout, timeout_at},
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Signal {
    Connecting,
    Live,
    Alert,
    Offline,
}

impl Signal {
    pub fn live(self) -> bool {
        matches!(self, Self::Live | Self::Alert)
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 24 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn widget_owner(html: &str, widget: &str) -> Option<String> {
    static IDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?m)(?:^|[;>])\s*(?:const|let|var)\s+(userId|widgetId)\s*=\s*['"]([a-zA-Z0-9_-]+)['"]"#,
        )
        .unwrap()
    });
    let mut owner = None;
    for caps in IDS.captures_iter(html) {
        let id = &caps[2];
        if &caps[1] == "widgetId" {
            if id != widget {
                return None;
            }
        } else if valid_id(id) && owner.as_deref().is_none_or(|old| old == id) {
            owner = Some(id.to_owned());
        } else {
            return None;
        }
    }
    owner
}

// The API's public account code isn't the internal ID used by the widget.
// Only read the owner's structured fields, never IDs in messages or links.
fn page_owner(html: &str) -> Option<String> {
    let (_, init) = html.split_once("UserPage.init({")?;
    let init = init.split_once("</script>").map_or(init, |(s, _)| s);
    let mut found = None;
    for (field, key) in [("tiers:", "userId"), ("posts:", "authorId")] {
        let Some(raw) = init
            .lines()
            .find_map(|line| line.trim_start().strip_prefix(field))
        else {
            continue;
        };
        let Ok(rows) = Vec::<Value>::deserialize(&mut serde_json::Deserializer::from_str(raw))
        else {
            continue;
        };
        for row in rows {
            let Some(id) = row[key].as_str() else {
                continue;
            };
            if !valid_id(id) || found.as_deref().is_some_and(|prev| prev != id) {
                return None;
            }
            found = Some(id.to_owned());
        }
    }
    found
}

fn profile_url(page: &str) -> Option<String> {
    let path = page
        .strip_prefix("https://donatello.to/")?
        .trim_end_matches('/');
    if !(1..=128).contains(&path.len())
        || matches!(path, "." | "..")
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return None;
    }
    Some(format!("https://donatello.to/{path}"))
}

async fn owner(client: &Client, token: &str) -> Result<String, Failure> {
    let key = if let Some(key) = poll::widget_key(token) {
        let widget = token.split('/').nth(4).ok_or(Failure::Retry)?;
        if let Ok(page) = poll::body(client.get(token)).await
            && let Some(id) = widget_owner(&String::from_utf8_lossy(&page), widget)
        {
            return Ok(id);
        }
        key
    } else {
        token
    };
    let me = poll::fetch(
        client
            .get("https://donatello.to/api/v1/me")
            .header("X-Token", key),
    )
    .await?;
    if me["success"] == false {
        return Err(Failure::Retry);
    }
    if let Some(id) = me["userId"].as_str().filter(|id| valid_id(id)) {
        return Ok(id.to_owned());
    }
    let url = me["page"]
        .as_str()
        .and_then(profile_url)
        .ok_or(Failure::Retry)?;
    let page = poll::body(client.get(url)).await?;
    page_owner(&String::from_utf8_lossy(&page)).ok_or(Failure::Retry)
}

fn own_alert(frame: &str, id: &str) -> bool {
    let Some(packet) = frame.strip_prefix("42") else {
        return false;
    };
    // Reject unrelated event names before parsing their payloads.
    if !packet
        .strip_prefix("[\"")
        .is_some_and(|s| s.starts_with(id))
    {
        return false;
    }
    let Ok((name, data)) = serde_json::from_str::<(&str, Value)>(packet) else {
        return false;
    };
    name == id && data["userId"] == id && !data["amount"].is_null() && data["isDecrement"] != true
}

async fn session(url: &str, id: &str, signals: &watch::Sender<Signal>) -> Result<()> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(1024 * 1024))
        .max_frame_size(Some(1024 * 1024));
    let wait = Duration::from_secs(10);
    let (mut ws, _) = timeout(wait, connect_async_with_config(url, Some(config), false)).await??;
    let first = timeout(wait, live::read(&mut ws)).await??;
    let hello: Value = serde_json::from_str(first.strip_prefix('0').context("open")?)?;
    let ms = hello["pingInterval"]
        .as_u64()
        .context("interval")?
        .saturating_add(hello["pingTimeout"].as_u64().context("timeout")?);
    let heartbeat = Duration::from_millis(ms.clamp(5000, 60000));
    timeout(wait, ws.send(Message::text("40"))).await??;
    let mut ready = false;
    let mut deadline = Instant::now() + wait;
    loop {
        let frame = timeout_at(deadline, live::read(&mut ws)).await??;
        if frame == "2" {
            timeout(wait, ws.send(Message::text("3"))).await??;
            if ready {
                deadline = Instant::now() + heartbeat;
            }
        } else if !ready {
            let ack: Value = serde_json::from_str(frame.strip_prefix("40").context("namespace")?)?;
            ensure!(ack["sid"].as_str().is_some_and(|s| !s.is_empty()));
            ready = true;
            deadline = Instant::now() + heartbeat;
            signals.send_replace(Signal::Live);
        } else if own_alert(&frame, id) {
            signals.send_replace(Signal::Alert);
        } else {
            ensure!(frame != "1" && !frame.starts_with("41") && !frame.starts_with("44"));
        }
    }
}

pub(super) async fn monitor(client: &Client, token: &str, signals: watch::Sender<Signal>) {
    let offline = || {
        if *signals.borrow() != Signal::Offline {
            signals.send_replace(Signal::Offline);
        }
    };
    let id = loop {
        match owner(client, token).await {
            Ok(id) => break id,
            Err(error) => {
                offline();
                sleep(Duration::from_secs(error.retry(300).1)).await;
            }
        }
    };
    let url = format!("wss://donatello.to/socket.io/?EIO=4&transport=websocket&userId={id}");
    let mut delay = 2;
    loop {
        let started = Instant::now();
        let _ = session(&url, &id, &signals).await;
        offline();
        if started.elapsed() > Duration::from_secs(60) {
            delay = 2;
        }
        sleep(Duration::from_secs(delay)).await;
        delay = (delay * 2).min(60);
    }
}
