//! Both DonatePay regions implement the same private Centrifugo channel.
//! Keep credentials, notification IDs and all network requests region-local.
use super::{
    Payment, Sink,
    live::Centrifuge,
    poll::{Cursor, Failure, fetch},
};
use anyhow::{Context, Result, ensure};
use reqwest::Client;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{Instant, sleep, sleep_until};

#[cfg(test)]
mod tests;

pub(super) fn origin(provider: &str) -> &'static str {
    match provider {
        "donatepay_ru" => "https://donatepay.ru",
        "donatepay_eu" => "https://donatepay.eu",
        _ => unreachable!(),
    }
}

pub(super) fn number(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|&n| n > 0)
}

pub(super) fn payment(row: &Value) -> Option<Payment> {
    if row["type"] != "donation" || !row["status"].is_null() && row["status"] != "success" {
        return None;
    }
    let id = number(&row["id"])?;
    let mut vars = match &row["vars"] {
        Value::String(raw) => serde_json::from_str::<Value>(raw).ok()?,
        v => v.clone(),
    };
    if !vars.is_object() {
        return None;
    }
    // Old releases stored transaction IDs. Notification IDs are a different sequence.
    vars["id"] = json!(format!("notification:{id}"));
    vars["username"] = vars["name"].take();
    vars["message"] = vars["comment"].take();
    vars["amount"] = vars["sum"].take();
    if vars["currency"].is_null() {
        vars["currency"] = row["currency"].clone();
    }
    Payment::read("local", &vars)
}

fn publication(data: &Value, user: u64) -> Option<(u64, Value)> {
    let mut row = data["notification"].clone();
    let id = number(&row["id"])?;
    if row["type"] != "donation"
        || !row["user_id"].is_null() && number(&row["user_id"]) != Some(user)
    {
        return None;
    }
    let transaction = &data["transaction"];
    if !transaction.is_null() {
        if transaction["status"]
            .as_str()
            .is_some_and(|s| s != "success")
            || transaction["type"]
                .as_str()
                .is_some_and(|s| s != "donation")
        {
            return None;
        }
        if row["currency"].is_null() {
            row["currency"] = transaction["currency"].clone();
        }
    }
    Some((id, row))
}

fn subscribe(
    client: &Client,
    endpoint: &str,
    key: &str,
    id: &str,
    channel: &str,
) -> reqwest::RequestBuilder {
    client.post(endpoint).form(&[
        ("access_token", key),
        ("client", id),
        ("channels[]", channel),
    ])
}

async fn stream(
    client: &Client,
    sink: &Sink,
    key: &str,
    user: u64,
    cursor: &mut Cursor,
) -> Result<()> {
    let host = origin(sink.provider);
    let endpoint = format!("{host}/api/v2/socket/token");
    let ws = format!(
        "wss://centrifugo.{}/connection/websocket",
        host.trim_start_matches("https://")
    );
    let channel = format!("$public:{user}");
    let connection = fetch(client.post(&endpoint).json(&json!({"access_token":key})))
        .await
        .ok()
        .context("connection")?;
    let feed = Centrifuge {
        url: &ws,
        channel: &channel,
        socket: connection["token"].as_str().context("socket")?,
    };
    feed.run(
        sink,
        |id| subscribe(client, &endpoint, key, id, &channel),
        |data| deliver(data, user, sink, cursor),
    )
    .await
}

fn deliver(data: &Value, user: u64, sink: &Sink, cursor: &mut Cursor) -> Result<()> {
    if let Some((id, row)) = publication(data, user) {
        let Cursor::DonatePay(after) = cursor else {
            unreachable!()
        };
        // A failed receipt write on the very first live order must stay
        // eligible for the recovery request.
        let last = after.get_or_insert(id - 1);
        ensure!(sink.event(&row));
        *last = (*last).max(id);
    }
    Ok(())
}

pub(super) async fn listen(client: &Client, sink: &Sink, key: &str) -> Result<()> {
    let profile = client
        .get(format!("{}/api/v1/user", origin(sink.provider)))
        .query(&[("access_token", key)]);
    let user = match fetch(profile).await {
        Ok(v) if v["status"] == "success" => number(&v["data"]["id"]).context("user")?,
        result => {
            let err = match result {
                Err(e) => e,
                Ok(v) => Failure::provider(&v),
            };
            let (status, wait) = err.retry(16);
            *sink.hub.links[sink.provider].status.lock() = status;
            sleep(Duration::from_secs(wait)).await;
            anyhow::bail!("profile")
        }
    };
    let mut cursor = Cursor::DonatePay(None);
    let mut next = Instant::now() + Duration::from_secs(16);
    loop {
        // No API timer while subscribed. When the socket fails, use the same
        // notification IDs to catch up, respecting the v1 request limit.
        let _ = stream(client, sink, key, user, &mut cursor).await;
        {
            let mut status = sink.hub.links[sink.provider].status.lock();
            if *status != "fallback" {
                *status = "retry";
            }
        }
        sleep_until(next).await;
        let result = loop {
            let Cursor::DonatePay(before) = cursor else {
                unreachable!()
            };
            let response = fetch(cursor.request(client, key, sink.provider)).await;
            let full = response
                .as_ref()
                .is_ok_and(|v| v["data"].as_array().is_some_and(|rows| rows.len() >= 50));
            let result = response.and_then(|v| cursor.accept(&v, sink));
            if !full
                || result.is_err()
                || matches!(cursor,Cursor::DonatePay(after) if after==before)
            {
                break result;
            }
            sleep(Duration::from_secs(16)).await;
        };
        let (status, wait) = match result {
            Ok(()) => ("fallback", 16),
            Err(e) => e.retry(16),
        };
        *sink.hub.links[sink.provider].status.lock() = status;
        next = Instant::now() + Duration::from_secs(wait);
        if matches!(status, "invalid_key" | "limited") {
            sleep_until(next).await;
        }
    }
}
