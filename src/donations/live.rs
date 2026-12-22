//! Read-only live subscriptions. Provider responses never go to logs or panel errors.
use super::Sink;
use anyhow::{Context, Result, ensure};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Duration};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

pub(super) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const WAIT: Duration = Duration::from_secs(15);

pub(super) async fn listen(sink: &Sink, token: &str) -> Result<()> {
    let client = reqwest::Client::builder()
        .connect_timeout(WAIT)
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    match sink.provider {
        "donationalerts" => alerts(&client, sink, token).await,
        "donatex" => donatex(sink, token).await,
        "donatty" => donatty(&client, sink, token).await,
        "donatepay_ru" | "donatepay_eu" => super::donatepay::listen(&client, sink, token).await,
        "donatello" => super::poll::listen(&client, sink, token).await,
        _ => unreachable!(),
    }
}

pub(super) async fn read(ws: &mut Socket) -> Result<String> {
    loop {
        let msg = timeout(Duration::from_secs(65), ws.next())
            .await?
            .context("closed")??;
        match msg {
            Message::Text(s) => return Ok(s.to_string()),
            Message::Binary(b) => return Ok(String::from_utf8(b.to_vec())?),
            Message::Close(_) => anyhow::bail!("closed"),
            Message::Ping(_) => ws.flush().await?,
            _ => {}
        }
    }
}

pub(super) fn dx_event(event: &Value) -> Option<&Value> {
    (event["type"] == 1 && event["target"] == "DonationCreated").then(|| &event["arguments"][0])
}

// SignalR JSON, direct WebSocket transport. Never change the public streamer status.
async fn donatex(sink: &Sink, token: &str) -> Result<()> {
    let mut request =
        "wss://donatex.gg/api/public-donations-hub?affectsOnline=false".into_client_request()?;
    let mut bearer = format!("Bearer {token}").parse::<reqwest::header::HeaderValue>()?;
    bearer.set_sensitive(true);
    request.headers_mut().insert("authorization", bearer);
    let (mut ws, _) = timeout(WAIT, connect_async(request)).await??;
    ws.send(Message::text("{\"protocol\":\"json\",\"version\":1}\u{1e}"))
        .await?;
    let mut handshake = true;
    let mut ping = tokio::time::interval(Duration::from_secs(12));
    ping.tick().await;
    let mut deadline = tokio::time::Instant::now() + WAIT;
    loop {
        tokio::select! {
            _=tokio::time::sleep_until(deadline)=>anyhow::bail!("timeout"),
            _=ping.tick()=>ws.send(Message::text("{\"type\":6}\u{1e}")).await?,
            data=read(&mut ws)=>{
                let data=data?;
                deadline=tokio::time::Instant::now()+Duration::from_secs(48);
                for frame in data.split('\u{1e}').filter(|s|!s.is_empty()){
                    let event:Value=serde_json::from_str(frame)?;
                    ensure!(event["error"].is_null() && event["type"]!=7);
                    if handshake {
                        ensure!(event.as_object().is_some_and(|obj|obj.is_empty()));
                        handshake=false;
                        sink.connected();
                    } else if let Some(d)=dx_event(&event) {
                        sink.event(d);
                    }
                }
            }
        }
    }
}

async fn da_call(request: reqwest::RequestBuilder, token: &str) -> Result<Value> {
    Ok(request
        .timeout(WAIT)
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}

pub(super) fn alert<'a>(event: &'a Value, channel: &str) -> Option<&'a Value> {
    let result = &event["result"];
    if result["channel"] != channel || !event["id"].is_null() {
        return None;
    }
    let data = if result["data"]["notification"].is_object() {
        &result["data"]
    } else {
        &result["data"]["data"]
    };
    let data = if data["data"].is_object() {
        &data["data"]
    } else {
        data
    };
    // Payment::read checks the event type after unwrapping either payload shape.
    data.is_object().then_some(data)
}

async fn alerts(client: &reqwest::Client, sink: &Sink, token: &str) -> Result<()> {
    let profile = da_call(
        client.get("https://www.donationalerts.com/api/v1/user/oauth"),
        token,
    )
    .await?;
    let user = &profile["data"];
    let channel = format!("$alerts:donation_{}", user["id"].as_u64().context("user")?);
    let socket = user["socket_connection_token"].as_str().context("token")?;
    let feed = Centrifuge {
        url: "wss://centrifugo.donationalerts.com/connection/websocket",
        channel: &channel,
        socket,
    };
    feed.run(
        sink,
        |id| {
            client
                .post("https://www.donationalerts.com/api/v1/centrifuge/subscribe")
                .bearer_auth(token)
                .json(&json!({"channels":[channel],"client":id}))
        },
        |data| {
            sink.event(data);
            Ok(())
        },
    )
    .await
}

pub(super) struct Centrifuge<'a> {
    pub url: &'a str,
    pub channel: &'a str,
    pub socket: &'a str,
}

impl Centrifuge<'_> {
    pub async fn run(
        &self,
        sink: &Sink,
        sign: impl Fn(&str) -> reqwest::RequestBuilder,
        mut receive: impl FnMut(&Value) -> Result<()>,
    ) -> Result<()> {
        let (mut ws, _) = timeout(WAIT, connect_async(self.url)).await??;
        ws.send(Message::text(
            json!({"params":{"token":self.socket},"id":1}).to_string(),
        ))
        .await?;
        let mut step = 1;
        loop {
            let frames = if step < 3 {
                timeout(WAIT, read(&mut ws)).await??
            } else {
                // Centrifugo v2 does not publish an application event on idle channels.
                match timeout(Duration::from_secs(22), read(&mut ws)).await {
                    Ok(data) => data?,
                    Err(_) => {
                        ws.send(Message::text(r#"{"method":7,"id":3}"#)).await?;
                        timeout(WAIT, read(&mut ws)).await??
                    }
                }
            };
            for frame in frames.lines().filter(|s| !s.is_empty()) {
                let event: Value = serde_json::from_str(frame)?;
                if event.as_object().is_some_and(|o| o.is_empty()) {
                    ws.send(Message::text("{}")).await?;
                    continue;
                }
                ensure!(event["error"].is_null());
                ensure!(event["result"]["type"] != 3 || event["result"]["channel"] != self.channel);
                if step == 1 && event["id"] == 1 {
                    let id = event["result"]["client"].as_str().context("client")?;
                    let result = super::poll::fetch(sign(id))
                        .await
                        .ok()
                        .context("signature")?;
                    let signed = &result["channels"][0];
                    ensure!(signed["channel"] == self.channel);
                    let key = signed["token"].as_str().context("subscription")?;
                    ws.send(Message::text(
                        json!({"method":1,"id":2,"params":{"channel":self.channel,"token":key}})
                            .to_string(),
                    ))
                    .await?;
                    step = 2;
                } else if step == 2
                    && (event["id"] == 2
                        || event["result"]["type"] == 1
                            && event["result"]["channel"] == self.channel)
                {
                    step = 3;
                    sink.connected();
                } else if step == 3
                    && let Some(data) = alert(&event, self.channel)
                {
                    receive(data)?;
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Moderation(VecDeque<Value>);

impl Moderation {
    pub(super) fn approved(&mut self, envelope: &Value) -> Option<Value> {
        let data = &envelope["data"];
        match envelope["type"].as_str()? {
            "donation.created" if data["source"] == "DONATTY" && data["isTest"] == false => {
                if data["moderation"]["status"] == "PENDING"
                    || data["media"]["moderation"]["status"] == "PENDING"
                {
                    if self.0.len() >= 128 {
                        self.0.pop_front();
                    }
                    self.0.push_back(data.clone());
                    None
                } else {
                    Some(data.clone())
                }
            }
            "donation.moderated" => {
                let pos = self.0.iter().position(|v| v["id"] == data["id"])?;
                let mut original = self.0.remove(pos)?;
                original["moderation"] = data["moderation"].clone();
                if original["media"].is_object() {
                    original["media"]["moderation"] = data["media"]["moderation"].clone();
                }
                Some(original)
            }
            _ => None,
        }
    }
}

// Centrifugo unidirectional HTTP transport sends newline-delimited frames;
// a frame can span several response chunks.
async fn donatty(client: &reqwest::Client, sink: &Sink, token: &str) -> Result<()> {
    let mut response = timeout(
        WAIT,
        client
            .post("https://api.donatty.com/v1/realtime/uni_http_stream")
            .bearer_auth(token)
            .json(&json!({}))
            .send(),
    )
    .await??
    .error_for_status()?;
    let mut line = Vec::new();
    let mut waiting = Moderation::default();
    while let Some(bytes) = timeout(Duration::from_secs(65), response.chunk()).await?? {
        for &b in &bytes {
            if b != b'\n' {
                ensure!(line.len() < 256 * 1024);
                line.push(b);
                continue;
            }
            if line.is_empty() {
                continue;
            }
            let event: Value = serde_json::from_slice(&line)?;
            line.clear();
            ensure!(event["disconnect"].is_null() && event["error"].is_null());
            if let Some(subs) = event["connect"]["subs"].as_object() {
                ensure!(subs.keys().any(|k| k.starts_with("donations:")));
                sink.connected();
            }
            if let Some(data) = waiting.approved(&event["pub"]["data"]) {
                sink.event(&data);
            }
        }
    }
    anyhow::bail!("closed")
}
