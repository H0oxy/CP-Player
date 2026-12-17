use super::{Api, Twitch};
use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use reqwest::Method;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    net::TcpStream,
    sync::mpsc,
    time::{sleep, timeout},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

const WS_URL: &str = "wss://eventsub.wss.twitch.tv/ws";
const SUBSCRIPTION: &str = "channel.channel_points_custom_reward_redemption.add";
const MAX_ORDERS: usize = 128;
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Order = (String, String, String);
type Queue = mpsc::Sender<Order>;

pub(super) struct Connection {
    socket: Socket,
    wait: Duration,
    id: String,
}

async fn frame(socket: &mut Socket) -> Result<Value> {
    loop {
        match socket.next().await.context("Нет связи")?? {
            Message::Text(text) => return Ok(serde_json::from_str(&text)?),
            Message::Close(_) => bail!("Соединение закрыто"),
            _ => continue,
        }
    }
}

async fn open(url: &str) -> Result<Connection> {
    let (mut socket, _) = connect_async(url).await?;
    let data = frame(&mut socket).await?;
    ensure!(
        data["metadata"]["message_type"] == "session_welcome",
        "Twitch не подтвердил подключение"
    );
    let session = &data["payload"]["session"];
    let seconds = session["keepalive_timeout_seconds"]
        .as_u64()
        .unwrap_or(10)
        .clamp(1, 600);
    let id = session["id"].as_str().context("Нет ID сессии")?.to_owned();
    Ok(Connection {
        socket,
        wait: Duration::from_secs(seconds + 5),
        id,
    })
}

impl Twitch {
    pub(super) async fn listen(&self, api: &Api) {
        let (tx, mut rx) = mpsc::channel::<Order>(MAX_ORDERS);
        // Keep socket reads independent of slow metadata lookups. Exactly one
        // validation at a time preserves FIFO and bounds yt-dlp processes.
        let consume = async {
            while let Some((id, user, text)) = rx.recv().await {
                crate::engine::order(self.engine.clone(), id, user, text).await;
            }
        };
        let network = async {
            let mut first = true;
            let mut delay = 1;
            loop {
                let result = async {
                    if first {
                        {
                            let _guard = self.commands.lock().await;
                            self.refresh(api).await?;
                        }
                        self.restore(api).await?;
                        first = false;
                    }
                    self.session(api, WS_URL, &tx).await
                }
                .await;
                let Err(e) = result else { return }; // authorization revoked
                {
                    let mut state = self.state.lock();
                    if state.online {
                        delay = 1;
                    }
                    state.online = false;
                }
                self.notice(format!("EventSub: {e}"));
                sleep(Duration::from_secs(delay)).await;
                delay = (delay * 2).min(30);
            }
        };
        tokio::select! {
            _ = network => (),
            _ = consume => (),
        }
    }

    pub(super) async fn subscribe(&self, api: &Api, url: &str, tx: &Queue) -> Result<Connection> {
        let conn = timeout(Duration::from_secs(15), open(url)).await??;
        api.request(
            Method::POST,
            "/eventsub/subscriptions",
            &[],
            json!({
                "type": SUBSCRIPTION, "version":"1",
                "condition":{"broadcaster_user_id":api.bid},
                "transport":{"method":"websocket","session_id":conn.id},
            }),
        )
        .await?;
        // EventSub does not replay missed notifications. Subscribe first so
        // purchases arriving during the Helix scan are buffered on the socket.
        self.reconcile(api, tx).await?;
        self.state.lock().online = true;
        Ok(conn)
    }

    pub(super) async fn reconcile(&self, api: &Api, tx: &Queue) -> Result<()> {
        let mut missed = Vec::new();
        for rid in self.ids() {
            missed.extend(api.unfulfilled(&rid).await?);
        }
        missed.sort_by(|a, b| a["redeemed_at"].as_str().cmp(&b["redeemed_at"].as_str()));
        for row in missed {
            self.enqueue(&row, tx);
        }
        Ok(())
    }

    async fn session(&self, api: &Api, url: &str, tx: &Queue) -> Result<()> {
        let mut conn = self.subscribe(api, url, tx).await?;
        loop {
            let data = timeout(conn.wait, frame(&mut conn.socket)).await??;
            let payload = &data["payload"];
            match data["metadata"]["message_type"].as_str() {
                Some("notification") => self.notification(payload, tx),
                Some("session_reconnect") => {
                    let url = payload["session"]["reconnect_url"]
                        .as_str()
                        .context("Нет адреса переноса сессии")?;
                    ensure!(
                        url.starts_with("wss://"),
                        "Некорректный адрес переноса сессии"
                    );
                    conn = self.handoff(&mut conn, url, tx).await?;
                }
                Some("revocation")
                    if payload["subscription"]["status"] == "authorization_revoked" =>
                {
                    return Ok(());
                }
                Some("revocation") => bail!("Подписка отозвана Twitch"),
                _ => (),
            }
        }
    }

    pub(super) async fn handoff(
        &self,
        old: &mut Connection,
        url: &str,
        tx: &Queue,
    ) -> Result<Connection> {
        // Twitch keeps sending notifications to the old socket until the new
        // socket receives its welcome. Read both during that overlap.
        let welcome = timeout(Duration::from_secs(25), open(url));
        tokio::pin!(welcome);
        loop {
            tokio::select! {
                result=&mut welcome=>return result?,
                msg=frame(&mut old.socket)=>match msg {
                    Ok(data) if data["metadata"]["message_type"]=="notification" => self.notification(&data["payload"],tx),
                    Ok(_) => (),
                    Err(_) => return welcome.await?,
                },
            }
        }
    }

    fn notification(&self, payload: &Value, tx: &Queue) {
        if payload["subscription"]["type"] == SUBSCRIPTION {
            self.enqueue(&payload["event"], tx);
        }
    }

    fn enqueue(&self, event: &Value, tx: &Queue) {
        let Some(order) = self.redeem(event) else {
            return;
        };
        let full = self
            .state
            .lock()
            .pending
            .values()
            .filter(|p| p.answer.is_none())
            .take(MAX_ORDERS + 1)
            .count()
            > MAX_ORDERS;
        if full || tx.try_send(order).is_err() {
            self.answer(event["id"].as_str().unwrap(), false);
            self.notice("Слишком много заказов. Запрошен возврат баллов");
        }
    }

    // Twitch can deliver the same purchase several times, including across reconnects.
    pub(super) fn redeem(&self, event: &Value) -> Option<Order> {
        let rid = event["reward"]["id"].as_str()?;
        let oid = event["id"].as_str()?;
        if !self.ids().iter().any(|id| id == rid) || !self.reserve(oid, rid) {
            return None;
        }
        let user = event["user_name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| event["user_login"].as_str())
            .unwrap_or("?");
        let text = event["user_input"].as_str().unwrap_or("");
        Some((
            oid.to_owned(),
            user.chars().take(50).collect(),
            text.chars().take(500).collect(),
        ))
    }
}
