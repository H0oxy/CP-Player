//! Read recent donations without exposing a webhook. The first successful
//! response belongs to the past. Only a new key or re-enabling resets it.
use super::Sink;
use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::Value;
use std::time::Duration;

#[cfg(test)]
mod tests;

const DONATEPAY: &str = "https://donatepay.eu/api/v1/transactions";
const DONATELLO: &str = "https://donatello.to/api/v1/donates";
const MAX_BYTES: usize = 1024 * 1024;

enum Cursor {
    DonatePay(Option<u64>),
    Donatello(Option<Page>),
}

struct Page {
    ids: Vec<String>,
    total: Option<u64>,
}

impl Cursor {
    fn request(&self, client: &Client, token: &str) -> RequestBuilder {
        match self {
            Self::DonatePay(after) => {
                let request = client.get(DONATEPAY).query(&[
                    ("access_token", token),
                    ("type", "donation"),
                    ("status", "success"),
                ]);
                match after {
                    None => request.query(&[("order", "DESC"), ("limit", "1")]),
                    Some(id) => request
                        .query(&[("order", "ASC"), ("limit", "50")])
                        .query(&[("after", id)]),
                }
            }
            Self::Donatello(_) => client
                .get(DONATELLO)
                .header("X-Token", token)
                .query(&[("page", 0), ("size", 50)]),
        }
    }

    fn accept(&mut self, data: &Value, sink: &Sink) -> Result<(), Failure> {
        match self {
            Self::DonatePay(after) => {
                if data["status"] != "success" {
                    return match data["message"].as_str() {
                        Some("Incorrect token" | "Empty token" | "Invalid token") => {
                            Err(Failure::Key)
                        }
                        _ => Err(Failure::Retry),
                    };
                }
                let rows = data["data"].as_array().ok_or(Failure::Retry)?;
                let mut entries = Vec::new();
                for row in rows {
                    let id = row["id"]
                        .as_u64()
                        .or_else(|| row["id"].as_str()?.parse().ok())
                        .filter(|&n| n > 0)
                        .ok_or(Failure::Retry)?;
                    entries.push((id, row));
                }
                entries.sort_by_key(|&(id, _)| id);
                if let Some(last) = after {
                    for (id, row) in entries {
                        if id > *last {
                            if !sink.event(row) {
                                break;
                            }
                            *last = id;
                        }
                    }
                } else {
                    *after = Some(entries.last().map_or(0, |&(id, _)| id));
                }
            }
            Self::Donatello(previous) => {
                if data["success"] == false || data["first"] == false {
                    return Err(Failure::Retry);
                }
                let rows = data["content"].as_array().ok_or(Failure::Retry)?;
                let total = data["total"].as_u64();
                if rows.len() > 100
                    || total.is_some_and(|n| n < rows.len() as u64 || n > 0 && rows.is_empty())
                {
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
                            return Ok(());
                        }
                    }
                }
                *previous = Some(Page { ids, total });
            }
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
enum Failure {
    Retry,
    Key,
    Limited(u64),
}

// Never propagate request URLs (DonatePay requires its key in the query),
// headers or provider error messages to the dock or logs.
async fn fetch(request: RequestBuilder) -> Result<Value, Failure> {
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
    serde_json::from_slice(&body).map_err(|_| Failure::Retry)
}

pub(super) async fn listen(client: &Client, sink: &Sink, token: &str) -> anyhow::Result<()> {
    let (mut cursor, interval) = match sink.provider {
        "donatepay_eu" => (Cursor::DonatePay(None), 16),
        "donatello" => (Cursor::Donatello(None), 15),
        _ => unreachable!(),
    };
    let mut retry = interval;
    loop {
        let result = fetch(cursor.request(client, token))
            .await
            .and_then(|data| cursor.accept(&data, sink));
        let (status, seconds) = match result {
            Ok(()) => {
                retry = interval;
                ("online", interval)
            }
            Err(Failure::Retry) => {
                retry = (retry * 2).min(120);
                ("retry", retry)
            }
            Err(Failure::Key) => ("invalid_key", 120),
            Err(Failure::Limited(wait)) => ("limited", wait),
        };
        *sink.hub.links[sink.provider].status.lock() = status;
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }
}
