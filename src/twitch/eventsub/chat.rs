//! Optional chat connection. The reward socket must keep working without
//! chat permissions and on channels where chat setup fails.
use super::*;
use crate::music::string;
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
struct Limits {
    seen: VecDeque<String>,
    last: HashMap<String, Instant>,
    sent: Option<Instant>,
}

fn has_badge(event: &Value, name: &str) -> bool {
    event["badges"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|b| b["set_id"] == name)
}

impl Limits {
    fn answer(&mut self, tw: &Twitch, bid: &str, data: &Value) -> Option<(String, String)> {
        let event = &data["payload"]["event"];
        let id = event["message_id"].as_str()?;
        let uid = event["chatter_user_id"].as_str()?;
        if data["payload"]["subscription"]["type"] != "channel.chat.message"
            || event["broadcaster_user_id"] != bid
            || event["source_broadcaster_user_id"]
                .as_str()
                .is_some_and(|s| s != bid)
            || uid.is_empty()
            || id.is_empty()
            || self.seen.iter().any(|k| k == id)
            || self
                .sent
                .is_some_and(|s| s.elapsed() < Duration::from_millis(1600))
        {
            return None;
        }
        let trigger = event["message"]["text"].as_str()?.trim().to_lowercase();
        let mut engine = tw.engine.lock();
        let config = &engine.s["interaction"];
        if config["enabled"] != true {
            return None;
        }
        let cmd = config["commands"]
            .as_array()?
            .iter()
            .find(|r| r["on"] == true && string(r, "name").to_lowercase() == trigger)?;
        let owner = uid == bid;
        let moderator = has_badge(event, "moderator");
        let allowed = owner
            || match string(cmd, "access") {
                "mods" => moderator,
                "subs" => {
                    moderator || has_badge(event, "subscriber") || has_badge(event, "founder")
                }
                "all" => true,
                _ => false,
            };
        let interval = Duration::from_secs(cmd["cooldown"].as_u64()?.min(3600));
        if !allowed
            || self
                .last
                .get(&trigger)
                .is_some_and(|t| t.elapsed() < interval)
        {
            return None;
        }
        let action = string(cmd, "action").to_owned();
        let reply = string(cmd, "reply").to_owned();
        let response =
            engine.chat_response(&action, &reply, string(event, "chatter_user_name"), uid)?;
        let now = Instant::now();
        self.sent = Some(now);
        self.last
            .retain(|_, t| t.elapsed() < Duration::from_secs(3600));
        self.last.insert(trigger, now);
        self.seen.push_back(id.to_owned());
        if self.seen.len() > 256 {
            self.seen.pop_front();
        }
        Some((id.into(), response))
    }
}

impl Twitch {
    pub(in crate::twitch) async fn chat_loop(&self, api: &Api) {
        let mut limits = Limits::default();
        let mut backoff = 2;
        loop {
            let enabled = api.chat && self.engine.lock().s["interaction"]["enabled"] == true;
            if !enabled {
                self.chat_changed.notified().await;
                continue;
            }
            let start = Instant::now();
            let changed = tokio::select! {
                _=self.chat_changed.notified()=>true,
                _=self.chat_session(api,&mut limits)=>false,
            };
            self.state.lock().chat_online = false;
            if changed {
                continue;
            }
            if start.elapsed() > Duration::from_secs(60) {
                backoff = 2;
            }
            tokio::select! {
                _=sleep(Duration::from_secs(backoff))=>{},
                _=self.chat_changed.notified()=>{},
            }
            backoff = (backoff * 2).min(60);
        }
    }

    async fn chat_session(&self, api: &Api, limits: &mut Limits) -> Result<()> {
        let mut conn = timeout(Duration::from_secs(15), open(WS_URL)).await??;
        api.request(
            Method::POST,
            "/eventsub/subscriptions",
            &[],
            json!({
                "type":"channel.chat.message","version":"1",
                "condition":{"broadcaster_user_id":api.bid,"user_id":api.bid},
                "transport":{"method":"websocket","session_id":conn.id}
            }),
        )
        .await?;
        self.state.lock().chat_online = true;
        let (tx, mut rx) = mpsc::channel::<(String, String)>(2);
        let send = async {
            while let Some((id, message)) = rx.recv().await {
                let sent=api.request(Method::POST,"/chat/messages",&[],json!({
                    "broadcaster_id":api.bid,"sender_id":api.bid,"message":message,"reply_parent_message_id":id
                })).await;
                if !sent.is_ok_and(|r| r["data"][0]["is_sent"] == true) {
                    self.notice(crate::i18n::text(
                        "Не удалось ответить в чат Twitch",
                        "Could not reply in Twitch chat",
                    ));
                }
            }
        };
        tokio::pin!(send);
        loop {
            let data = tokio::select! {
                _=&mut send=>return Ok(()),
                data=timeout(conn.wait,frame(&mut conn.socket))=>data??,
            };
            match data["metadata"]["message_type"].as_str() {
                Some("notification") => {
                    if let Ok(permit) = tx.try_reserve()
                        && let Some(reply) = limits.answer(self, &api.bid, &data)
                    {
                        permit.send(reply);
                    }
                }
                Some("session_reconnect") => {
                    let url = data["payload"]["session"]["reconnect_url"]
                        .as_str()
                        .context("missing chat handoff")?;
                    ensure!(url.starts_with("wss://"));
                    conn = timeout(Duration::from_secs(15), open(url)).await??;
                }
                Some("revocation") => return Ok(()),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_enabled_authorized_commands_reply_to_local_chat_once() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let mut limits = Limits::default();
        let mut data = json!({"payload":{"subscription":{"type":"channel.chat.message"},"event":{
          "broadcaster_user_id":"b","chatter_user_id":"u","chatter_user_name":"Alex",
          "message_id":"n","message":{"text":"!HI"},"badges":[]
        }}});
        let answer = |l: &mut Limits, d: &Value| l.answer(&app.twitch, "b", d);
        assert!(answer(&mut limits, &data).is_none());
        app.inner.lock().s["interaction"] = json!({"enabled":true,"commands":[
            {"name":"!hi","on":true,"action":"reply","reply":"Hi {user}","access":"mods","cooldown":20}]});
        assert!(answer(&mut limits, &data).is_none());
        data["payload"]["event"]["badges"] = json!([{"set_id":"moderator"}]);
        data["payload"]["event"]["source_broadcaster_user_id"] = json!("foreign");
        assert!(answer(&mut limits, &data).is_none());
        data["payload"]["event"]["source_broadcaster_user_id"] = Value::Null;
        assert_eq!(answer(&mut limits, &data).unwrap().1, "♫ Hi Alex");
        limits.sent = None;
        limits.last.clear();
        assert!(answer(&mut limits, &data).is_none());
        data["payload"]["event"]["message_id"] = json!("n2");
        assert!(answer(&mut limits, &data).is_some());
        limits.sent = None;
        data["payload"]["event"]["message_id"] = json!("n3");
        assert!(answer(&mut limits, &data).is_none());
    }
}
