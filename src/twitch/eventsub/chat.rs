//! Optional chat connection. The reward socket must keep working without
//! chat permissions and on channels where chat setup fails.
use super::*;
use crate::music::string;
use crate::twitch::access::Audience;
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Default)]
struct Limits {
    seen: VecDeque<String>,
    last: HashMap<String, Instant>,
    sent: Option<Instant>,
    ballots: HashMap<String, Ballot>,
    audience: Option<(u64, Instant, Option<u64>)>,
}

struct Ballot {
    needed: u64,
    users: HashSet<String>,
}

struct Command {
    id: String,
    uid: String,
    user: String,
    badges: Value,
    trigger: String,
    rule: Value,
    track: Option<u64>,
}

impl Command {
    fn parse(tw: &Twitch, bid: &str, data: &Value) -> Option<Self> {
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
        {
            return None;
        }
        let trigger = event["message"]["text"].as_str()?.trim().to_lowercase();
        let engine = tw.engine.lock();
        let config = &engine.s["interaction"];
        if config["enabled"] != true {
            return None;
        }
        let rule = config["commands"]
            .as_array()?
            .iter()
            .find(|r| r["on"] == true && string(r, "name").to_lowercase() == trigger)?;
        Some(Self {
            id: id.into(),
            uid: uid.into(),
            user: string(event, "chatter_user_name").into(),
            badges: event["badges"].clone(),
            trigger,
            rule: rule.clone(),
            track: engine.chat_track(),
        })
    }

    async fn authorize(self, api: &Api) -> Option<Self> {
        api.allowed(Audience::parse(&self.rule)?, &self.uid, Some(&self.badges))
            .await
            .ok()?
            .then_some(self)
    }
}

impl Limits {
    // Freeze the viewer count on the first eligible vote for this track.
    // Retry an offline/failed lookup after a short delay, never assume one viewer.
    async fn viewers(&mut self, api: &Api, track: u64) -> Option<u64> {
        if let Some((id, at, n)) = self.audience {
            if id == track && (n.is_some() || at.elapsed() < Duration::from_secs(10)) {
                return n;
            }
            if id != track {
                self.ballots.clear();
            }
        }
        let data = timeout(
            Duration::from_secs(5),
            api.request(
                Method::GET,
                "/streams",
                &[("user_id", &api.bid)],
                Value::Null,
            ),
        )
        .await
        .ok()
        .and_then(Result::ok);
        let n = data
            .as_ref()
            .and_then(|v| {
                v["data"]
                    .as_array()?
                    .iter()
                    .find(|row| row["user_id"] == api.bid)?["viewer_count"]
                    .as_u64()
            })
            .filter(|&n| n > 0);
        self.audience = Some((track, Instant::now(), n));
        n
    }

    async fn answer(&mut self, tw: &Twitch, api: &Api, msg: Command) -> Option<(String, String)> {
        let Command {
            id,
            uid,
            user,
            trigger,
            rule,
            track,
            ..
        } = msg;
        if self.seen.contains(&id) {
            return None;
        }
        self.seen.push_back(id.clone());
        if self.seen.len() > 256 {
            self.seen.pop_front();
        }
        let action = string(&rule, "action");
        let percent = if action == "skip" {
            rule["vote_percent"].as_u64().unwrap_or(0)
        } else {
            0
        };
        let snapshot = if percent > 0
            && let Some(track) = track
        {
            if tw.engine.lock().chat_track() != Some(track) {
                return None;
            }
            self.viewers(api, track).await
        } else {
            None
        };
        let mut engine = tw.engine.lock();
        let config = &engine.s["interaction"];
        if config["enabled"] != true
            || !config["commands"].as_array()?.contains(&rule)
            || (action == "skip" && track != engine.chat_track())
        {
            return None;
        }
        let interval = Duration::from_secs(rule["cooldown"].as_u64()?.min(3600));
        let limited = self
            .sent
            .is_some_and(|t| t.elapsed() < Duration::from_millis(1600))
            || self
                .last
                .get(&trigger)
                .is_some_and(|t| t.elapsed() < interval);
        let mut progress = None;
        let mut won = false;
        if percent > 0 && track.is_some() {
            if let Some(viewers) = snapshot {
                let min = rule["vote_min"].as_u64().unwrap_or(2).clamp(2, 1000);
                let ballot = self
                    .ballots
                    .entry(trigger.clone())
                    .or_insert_with(|| Ballot {
                        needed: viewers.saturating_mul(percent).div_ceil(100).max(min),
                        users: HashSet::new(),
                    });
                if ballot.users.len() as u64 >= ballot.needed || !ballot.users.insert(uid.clone()) {
                    return None;
                }
                won = ballot.users.len() as u64 >= ballot.needed;
                if !won {
                    progress = Some(format!(
                        "♫ {} · {} / {}",
                        crate::i18n::text("Голоса за пропуск", "Skip votes"),
                        ballot.users.len(),
                        ballot.needed
                    ));
                }
            } else {
                progress = Some(
                    crate::i18n::text(
                        "♫ Не удалось узнать число зрителей. Попробуйте позже",
                        "♫ Viewer count unavailable. Try again later",
                    )
                    .into(),
                );
            }
        }
        // Throttle progress messages, never the votes themselves or the winning reply.
        if limited && !won {
            return None;
        }
        let response = match progress {
            Some(text) => text,
            None => engine.chat_response(action, string(&rule, "reply"), &user, &uid)?,
        };
        let now = Instant::now();
        self.sent = Some(now);
        self.last
            .retain(|_, t| t.elapsed() < Duration::from_secs(3600));
        self.last.insert(trigger, now);
        Some((id, response))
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
                limits.ballots.clear();
                limits.audience = None;
                continue;
            }
            if start.elapsed() > Duration::from_secs(60) {
                backoff = 2;
            }
            tokio::select! {
                _=sleep(Duration::from_secs(backoff))=>{},
                _=self.chat_changed.notified()=>{
                    limits.ballots.clear();
                    limits.audience = None;
                },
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
        let (incoming, commands) = mpsc::channel::<Command>(512);
        let handle = async {
            let checked = stream::unfold(commands, |mut rx| async move {
                rx.recv().await.map(|cmd| (cmd, rx))
            })
            .map(|cmd| cmd.authorize(api))
            .buffered(8);
            tokio::pin!(checked);
            while let Some(command) = checked.next().await {
                let Some(command) = command else { continue };
                if let Some(reply) = limits.answer(self, api, command).await
                    && tx.send(reply).await.is_err()
                {
                    return;
                }
            }
        };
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
                sleep(Duration::from_millis(1600)).await;
            }
        };
        tokio::pin!(send, handle);
        loop {
            let data = tokio::select! {
                _=&mut send=>return Ok(()),
                _=&mut handle=>return Ok(()),
                data=timeout(conn.wait,frame(&mut conn.socket))=>data??,
            };
            match data["metadata"]["message_type"].as_str() {
                Some("notification") => {
                    if let Some(command) = Command::parse(self, &api.bid, &data) {
                        let _ = incoming.try_send(command);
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
    use crate::twitch::tests::mock_twitch;
    use axum::{Json, Router, routing::get};

    fn play(tw: &Twitch) {
        let mut engine = tw.engine.lock();
        engine.enqueue_manual(
            json!({"url":"https://youtu.be/abcd1234567","title":"Test","duration":180}),
        );
        let eid = engine.snapshot()["personal_queue"][0]["eid"].clone();
        engine
            .command(&json!({"cmd":"play_now","eid":eid}))
            .unwrap();
        assert!(engine.chat_track().is_some());
    }

    fn vote(tw: &Twitch, uid: &str, id: &str) -> Command {
        Command::parse(tw,"account",&json!({"payload":{"subscription":{"type":"channel.chat.message"},"event":{
            "broadcaster_user_id":"account","chatter_user_id":uid,"message_id":id,"message":{"text":"!скип"},"badges":[]
        }}})).unwrap()
    }

    #[tokio::test]
    async fn votes_count_through_cooldowns_once_per_user_and_never_cross_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let (tw, api) = mock_twitch(
            dir.path(),
            Router::new().route(
                "/streams",
                get(|| async { Json(json!({"data":[{"user_id":"account","viewer_count":9}]})) }),
            ),
        )
        .await
        .unwrap();
        tw.engine.lock().s["interaction"] = json!({"enabled":true,"commands":[
            {"on":true,"name":"!скип","action":"skip","access":"all","cooldown":20,"vote_percent":25,"vote_min":2}]});
        let mut limits = Limits::default();
        play(&tw);
        let stale = vote(&tw, "user", "old");
        let first = limits.answer(&tw, &api, vote(&tw, "a", "1")).await.unwrap();
        assert!(first.1.ends_with("1 / 3"));
        for (uid, id) in [("a", "2"), ("b", "1"), ("b", "3")] {
            assert!(limits.answer(&tw, &api, vote(&tw, uid, id)).await.is_none());
        }
        assert_eq!(limits.ballots["!скип"].users.len(), 2);
        assert!(tw.engine.lock().chat_track().is_some());
        assert!(
            limits
                .answer(&tw, &api, vote(&tw, "c", "4"))
                .await
                .is_some()
        );
        assert!(tw.engine.lock().chat_track().is_none());
        play(&tw);
        assert!(limits.answer(&tw, &api, stale).await.is_none());
        limits.answer(&tw, &api, vote(&tw, "a", "5")).await;
        assert_eq!(limits.ballots["!скип"].users.len(), 1);
        assert!(tw.engine.lock().chat_track().is_some());
    }

    #[tokio::test]
    async fn missing_online_never_turns_a_vote_into_instant_skip() {
        let dir = tempfile::tempdir().unwrap();
        let (tw, api) = mock_twitch(
            dir.path(),
            Router::new().route("/streams", get(|| async { Json(json!({"data":[]})) })),
        )
        .await
        .unwrap();
        tw.engine.lock().s["interaction"] = json!({"enabled":true,"commands":[
            {"on":true,"name":"!скип","action":"skip","access":"all","cooldown":0,"vote_percent":1}]});
        let mut limits = Limits::default();
        play(&tw);
        for uid in ["a", "b", "c"] {
            limits.answer(&tw, &api, vote(&tw, uid, uid)).await;
        }
        assert!(limits.ballots.is_empty());
        assert!(tw.engine.lock().chat_track().is_some());
    }
    async fn answer(
        limits: &mut Limits,
        tw: &Twitch,
        api: &Api,
        data: &Value,
    ) -> Option<(String, String)> {
        let msg = Command::parse(tw, &api.bid, data)?.authorize(api).await?;
        limits.answer(tw, api, msg).await
    }

    #[tokio::test]
    async fn only_enabled_authorized_commands_reply_to_local_chat_once() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = crate::App::new(dir.path());
        let mut limits = Limits::default();
        let mut data = json!({"payload":{"subscription":{"type":"channel.chat.message"},"event":{
          "broadcaster_user_id":"b","chatter_user_id":"u","chatter_user_name":"Alex",
          "message_id":"n","message":{"text":"!HI"},"badges":[]
        }}});
        let mut api = Api::mock(dir.path().join("mock.json"), String::new()).unwrap();
        api.bid = "b".into();
        assert!(
            answer(&mut limits, &app.twitch, &api, &data)
                .await
                .is_none()
        );
        app.inner.lock().s["interaction"] = json!({"enabled":true,"commands":[
            {"name":"!hi","on":true,"action":"reply","reply":"Hi {user}","access":"mods","cooldown":20}]});
        assert!(
            answer(&mut limits, &app.twitch, &api, &data)
                .await
                .is_none()
        );
        data["payload"]["event"]["badges"] = json!([{"set_id":"moderator"}]);
        data["payload"]["event"]["source_broadcaster_user_id"] = json!("foreign");
        assert!(
            answer(&mut limits, &app.twitch, &api, &data)
                .await
                .is_none()
        );
        data["payload"]["event"]["source_broadcaster_user_id"] = Value::Null;
        assert_eq!(
            answer(&mut limits, &app.twitch, &api, &data)
                .await
                .unwrap()
                .1,
            "♫ Hi Alex"
        );
        limits.sent = None;
        limits.last.clear();
        assert!(
            answer(&mut limits, &app.twitch, &api, &data)
                .await
                .is_none()
        );
        data["payload"]["event"]["message_id"] = json!("n2");
        assert!(
            answer(&mut limits, &app.twitch, &api, &data)
                .await
                .is_some()
        );
        limits.sent = None;
        data["payload"]["event"]["message_id"] = json!("n3");
        assert!(
            answer(&mut limits, &app.twitch, &api, &data)
                .await
                .is_none()
        );
    }
}
