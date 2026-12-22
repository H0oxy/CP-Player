//! Read recent donations without exposing a webhook. The first successful
//! response belongs to the past. Only a new key or re-enabling resets it.
use super::{
    Sink,
    donatello::{self, Signal},
    donatepay,
};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::Value;
use std::time::Duration;

#[cfg(test)]
mod tests;

const DONATELLO: &str = "https://donatello.to/api/v1/donates";
const MAX_BYTES: usize = 1024 * 1024;

pub(super) enum Cursor {
    DonatePay(Option<u64>),
    Donatello(Option<Page>),
}

pub(super) struct Page {
    ids: Vec<String>,
    total: Option<u64>,
}

impl Cursor {
    pub(super) fn request(&self, client: &Client, token: &str, provider: &str) -> RequestBuilder {
        match self {
            Self::DonatePay(after) => {
                let request = client
                    .get(format!(
                        "{}/api/v1/notifications",
                        donatepay::origin(provider)
                    ))
                    .query(&[("access_token", token), ("type", "donation")]);
                match after {
                    None => request.query(&[("order", "DESC"), ("limit", "1")]),
                    Some(id) => request
                        .query(&[("order", "ASC"), ("limit", "50")])
                        .query(&[("after", id)]),
                }
            }
            Self::Donatello(_) => list(client, token, 0),
        }
    }

    pub(super) fn accept(&mut self, data: &Value, sink: &Sink) -> Result<(), Failure> {
        match self {
            Self::DonatePay(after) => {
                if data["status"] != "success" {
                    return Err(Failure::provider(data));
                }
                let rows = data["data"].as_array().ok_or(Failure::Retry)?;
                let mut entries = Vec::new();
                for row in rows {
                    if let Some(id) = donatepay::number(&row["id"]) {
                        entries.push((id, row));
                    }
                }
                entries.sort_by_key(|&(id, _)| id);
                if let Some(last) = after {
                    for (id, row) in entries {
                        if id > *last {
                            if !sink.event(row) {
                                return Err(Failure::Retry);
                            }
                            *last = id;
                        }
                    }
                } else {
                    *after = Some(entries.last().map_or(0, |&(id, _)| id));
                }
            }
            Self::Donatello(previous) => {
                if data["success"] == false {
                    return Err(Failure::Retry);
                }
                let rows = data["content"].as_array().ok_or(Failure::Retry)?;
                let total = data["total"].as_u64();
                if total.is_some_and(|n| n < rows.len() as u64 || n > 0 && rows.is_empty()) {
                    return Err(Failure::Retry);
                }
                let ids = rows
                    .iter()
                    .map(|row| {
                        row["pubId"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty() && s.len() <= 128 && *s != "0")
                            .map(str::to_owned)
                    })
                    .collect::<Option<Vec<_>>>()
                    .ok_or(Failure::Retry)?;
                if let Some(old) = previous {
                    // A temporarily empty response must not erase the boundary
                    // between account history and the current listening session.
                    if ids.is_empty() && !old.ids.is_empty() && total.is_none() {
                        return Err(Failure::Retry);
                    }
                    // pubId is opaque. Stop at any overlapping ID even if the
                    // previous first item has been removed. Never replay a
                    // whole old page just because its head disappeared.
                    let count = ids
                        .iter()
                        .position(|id| old.ids.contains(id))
                        .unwrap_or_else(|| match (total, old.total) {
                            (Some(n), Some(before)) => {
                                n.saturating_sub(before).min(rows.len() as u64) as usize
                            }
                            _ if old.ids.is_empty() => rows.len(),
                            _ => 0,
                        });
                    for row in rows[..count].iter().rev() {
                        if !sink.event(row) {
                            return Err(Failure::Retry);
                        }
                    }
                }
                *previous = Some(Page {
                    ids: ids.into_iter().take(50).collect(),
                    total,
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Failure {
    Retry,
    Key,
    Limited(u64),
}

impl Failure {
    pub(super) fn provider(data: &Value) -> Self {
        match data["message"].as_str() {
            Some("Incorrect token" | "Empty token" | "Invalid token") => Self::Key,
            _ => Self::Retry,
        }
    }

    pub(super) fn retry(self, delay: u64) -> (&'static str, u64) {
        match self {
            Self::Retry => ("retry", delay),
            Self::Key => ("invalid_key", 120),
            Self::Limited(wait) => ("limited", wait),
        }
    }
}

// Never propagate request URLs (DonatePay requires its key in the query),
// headers or provider error messages to the dock or logs.
pub(super) async fn fetch(request: RequestBuilder) -> Result<Value, Failure> {
    serde_json::from_slice(&body(request).await?).map_err(|_| Failure::Retry)
}

pub(super) async fn body(request: RequestBuilder) -> Result<Vec<u8>, Failure> {
    let mut response = request
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|_| Failure::Retry)?;
    match response.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Failure::Key),
        StatusCode::TOO_MANY_REQUESTS => {
            let wait = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                .unwrap_or(60);
            return Err(Failure::Limited(wait.clamp(16, 3600)));
        }
        StatusCode::OK => {}
        _ => return Err(Failure::Retry),
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Retry)? {
        if body.len() + chunk.len() > MAX_BYTES {
            return Err(Failure::Retry);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

// A dedicated Donatello alert widget can wake the API reader. Its payload
// alone is never sufficient to place an order. Only allow the fixed origin.
pub(super) fn widget_key(url: &str) -> Option<&str> {
    let path = url.strip_prefix("https://donatello.to/widget/")?;
    let path = path.strip_suffix('/').unwrap_or(path);
    let (id, token) = path.split_once("/token/")?;
    let safe = |s: &str| {
        s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    };
    (safe(id) && safe(token) && (1..=128).contains(&id.len()) && token.len() >= 8).then_some(token)
}

fn list(client: &Client, key: &str, page: u64) -> RequestBuilder {
    client
        .get(DONATELLO)
        .header("X-Token", key)
        .query(&[("page", page), ("size", 50)])
}

impl Page {
    // When the unread tail spans several pages, begin with the oldest
    // missing records. Commit each page separately so retries resume there.
    fn older_pages(&self, data: &Value) -> u64 {
        let Some(rows) = data["content"].as_array() else {
            return 0;
        };
        if rows.is_empty()
            || data["last"] == true
            || data["success"] == false
            || rows
                .iter()
                .any(|row| self.ids.iter().any(|id| row["pubId"] == *id))
        {
            return 0;
        }
        let Some((total, old)) = data["total"].as_u64().zip(self.total) else {
            return 0;
        };
        total.saturating_sub(old).saturating_sub(1) / rows.len() as u64
    }
}

async fn donatello(
    request: &impl Fn(u64) -> RequestBuilder,
    cursor: &mut Cursor,
    sink: &Sink,
) -> Result<(), Failure> {
    let first = fetch(request(0)).await?;
    if first["first"] == false || first["page"].as_u64().is_some_and(|p| p != 0) {
        return Err(Failure::Retry);
    }
    if let Cursor::Donatello(Some(previous)) = cursor {
        let pages = previous.older_pages(&first);
        if pages > 0 {
            let size = first["content"].as_array().ok_or(Failure::Retry)?.len() as u64;
            let total = first["total"].as_u64().ok_or(Failure::Retry)?;
            for page in (1..=pages).rev() {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let mut older = fetch(request(page)).await?;
                if older["page"].as_u64() != Some(page)
                    || older["total"] != first["total"]
                    || older["content"].as_array().is_none_or(|rows| {
                        rows.is_empty() || rows.len() as u64 != size.min(total - page * size)
                    })
                {
                    return Err(Failure::Retry);
                }
                // Omit newer pages from this partial snapshot's total.
                older["total"] = Value::from(total - page * size);
                cursor.accept(&older, sink)?;
            }
        }
    }
    cursor.accept(&first, sink)
}

async fn wait_for_alert(client: &Client, url: &str, previous: &mut Value) -> Result<(), Failure> {
    let info = format!("{}/info", url.trim_end_matches('/'));
    loop {
        let event = fetch(client.get(&info)).await?;
        if event["success"] == false {
            return Err(Failure::Retry);
        }
        if !event["amount"].is_null() && event != *previous {
            *previous = event;
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

fn latest(cursor: &Cursor) -> Option<String> {
    match cursor {
        Cursor::Donatello(Some(page)) => page.ids.first().cloned(),
        _ => None,
    }
}

pub(super) async fn listen(client: &Client, sink: &Sink, token: &str) -> anyhow::Result<()> {
    let mut cursor = Cursor::Donatello(None);
    let widget = widget_key(token);
    let key = widget.unwrap_or(token);
    let status = &sink.hub.links[sink.provider].status;
    // Establish the history boundary before connecting to the widget.
    let request = |page| list(client, key, page);
    if let Err(e) = donatello(&request, &mut cursor, sink).await {
        let (state, delay) = e.retry(30);
        *status.lock() = state;
        tokio::time::sleep(Duration::from_secs(delay)).await;
        anyhow::bail!("Donatello API");
    }
    let (signals, mut events) = tokio::sync::watch::channel(Signal::Connecting);
    let reader = read_feed(
        client,
        sink,
        widget.map(|_| token),
        cursor,
        &mut events,
        request,
    );
    tokio::select! {
        _=donatello::monitor(client,token,signals)=>{},
        _=reader=>{},
    }
    Ok(())
}

async fn read_feed(
    client: &Client,
    sink: &Sink,
    widget: Option<&str>,
    mut cursor: Cursor,
    events: &mut tokio::sync::watch::Receiver<Signal>,
    request: impl Fn(u64) -> RequestBuilder,
) {
    use tokio::time::{Instant, sleep, sleep_until};

    let status = &sink.hub.links[sink.provider].status;
    let mut last_alert = Value::Null;
    let mut retry = 15;
    let mut verify_again = false;
    let mut earliest = Instant::now();
    let mut widget_retry = Instant::now();
    loop {
        let mode = *events.borrow();
        *status.lock() = match mode {
            Signal::Connecting => "connecting",
            Signal::Offline if widget_retry > Instant::now() => "fallback",
            Signal::Offline => "polling",
            Signal::Live | Signal::Alert => "online",
        };
        // Reconcile on silence too. Only use the old widget path when offline.
        let delay = if verify_again {
            1
        } else if mode.live() {
            60
        } else {
            15
        };
        let alert = tokio::select! {
            biased;
            changed = events.changed() => {
                if changed.is_err() { return; }
                *events.borrow_and_update() == Signal::Alert
            }
            result = wait_for_alert(client, widget.unwrap_or_default(), &mut last_alert),
                if widget.is_some() && mode == Signal::Offline && widget_retry <= Instant::now() => {
                if let Err(e) = result {
                    widget_retry = Instant::now() + Duration::from_secs(e.retry(15).1);
                    continue;
                }
                true
            }
            _ = sleep(Duration::from_secs(delay)) => false,
        };
        // Collapse bursts. Events must not bypass the API's backoff.
        sleep_until(earliest).await;
        let head = latest(&cursor);
        match donatello(&request, &mut cursor, sink).await {
            Err(e) => {
                retry = (retry * 2).min(120);
                let (state, seconds) = e.retry(retry);
                *status.lock() = state;
                sleep(Duration::from_secs(seconds)).await;
                verify_again = true;
            }
            Ok(()) => {
                retry = 15;
                earliest = Instant::now() + Duration::from_secs(1);
                // An alert can arrive before the list includes its payment.
                verify_again = alert && head == latest(&cursor);
            }
        }
    }
}
