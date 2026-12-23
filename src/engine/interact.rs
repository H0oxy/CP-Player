//! Request moderation and public chat data. Never send order receipts or
//! private track links to a chat command.
use super::*;
use crate::i18n::text;
use crate::twitch::access::{Audience, scopes};
use anyhow::ensure;
#[cfg(test)]
mod tests;

pub(super) const MAX_AVOID: usize = 100;

pub fn roulette_trigger(settings: &Value, message: &str, source: &str) -> bool {
    let r = &settings["interaction"]["roulette"];
    r[source] == true
        && !message.trim().is_empty()
        && message.trim().to_lowercase() == string(r, "trigger").trim().to_lowercase()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn source(label: &str) -> &str {
    if label.is_empty() {
        "Twitch"
    } else {
        label.split(" · ").next().unwrap_or(label)
    }
}

fn active(row: &Value, time: u64) -> bool {
    row["until"].as_u64().is_some_and(|t| t == 0 || t > time)
}

fn same_user(row: &Value, name: &str, id: &str, platform: &str) -> bool {
    if row["source"] != "*" && row["source"] != platform {
        return false;
    }
    let uid = string(row, "uid");
    if !uid.is_empty() && !id.is_empty() {
        return uid == id;
    }
    string(row, "name").to_lowercase() == name.trim().to_lowercase()
}

fn word(word: &str) -> bool {
    (1..=32).contains(&word.chars().count())
        && !word.chars().any(|c| c.is_control() || c.is_whitespace())
}

impl Engine {
    pub fn transition_preview(&self) -> Value {
        self.last_mix.clone()
    }
    pub fn history_url(&self, hid: &Value) -> Option<&str> {
        self.log
            .iter()
            .find(|r| r["id"] == *hid)?
            .get("url")?
            .as_str()
            .filter(|s| !s.is_empty())
    }
    pub fn interaction_view(&self) -> Value {
        let time = now();
        let bans:Vec<_>=self.s["request_bans"].as_array().into_iter().flatten()
            .filter(|r|active(r,time)).map(|r|json!({"key":r["key"],"source":r["source"],"name":r["name"],"until":r["until"]})).collect();
        let lists: Vec<_> = self
            .lib
            .lists
            .iter()
            .map(|p| json!({"id":p.id,"name":p.name,"length":p.tracks.len()}))
            .collect();
        json!({"instance":self.instance,"bans":bans,"config":self.s["interaction"],"lists":lists,
            "role_scopes":scopes(&self.s["interaction"])})
    }

    pub fn save_interaction(&mut self, data: &Value) -> Result<()> {
        let bad = text(
            "Проверьте параметры интерактива",
            "Check interaction settings",
        );
        let r = &data["roulette"];
        ensure!(
            data["enabled"].is_boolean()
                && r["points"].is_boolean()
                && r["donations"].is_boolean()
                && Audience::points(r).is_some()
                && word(string(r, "trigger"))
                && r["reward"].is_string()
                && string(r, "reward").len() <= 128
                && r["playlist"].is_string()
                && r["avoid"].as_u64().is_some_and(|n| n <= 100),
            bad
        );
        if r["points"] == true || r["donations"] == true {
            ensure!(
                self.lib
                    .get(string(r, "playlist"))
                    .is_some_and(|p| !p.tracks.is_empty()),
                text(
                    "Выберите непустой плейлист для рулетки",
                    "Choose a non-empty roulette playlist"
                )
            );
        }
        let rows = data["commands"].as_array().context(bad)?;
        ensure!(rows.len() <= 24, bad);
        let mut words = HashSet::new();
        for row in rows {
            let name = string(row, "name");
            ensure!(
                word(name)
                    && row["on"].is_boolean()
                    && matches!(
                        string(row, "action"),
                        "track" | "link" | "queue" | "when" | "skip" | "reply"
                    )
                    && Audience::parse(row).is_some()
                    && row
                        .get("vote_percent")
                        .is_none_or(|v| v.as_u64().is_some_and(|n| n <= 100))
                    && row
                        .get("vote_min")
                        .is_none_or(|v| v.as_u64().is_some_and(|n| (2..=1000).contains(&n)))
                    && row["cooldown"].as_u64().is_some_and(|s| s <= 3600)
                    && row["reply"].is_string()
                    && string(row, "reply").chars().count() <= 350
                    && (string(row, "action") != "reply"
                        || !string(row, "reply").trim().is_empty()),
                bad
            );
            ensure!(
                words.insert(name.to_lowercase()),
                text(
                    "Названия команд должны различаться",
                    "Command names must be unique"
                )
            );
        }
        ensure!(data.to_string().len() <= 32768, bad);
        self.save_field("interaction", data.clone())
    }

    fn save_field(&mut self, key: &str, data: Value) -> Result<()> {
        let old = self.s[key].take();
        self.s[key] = data;
        if let Err(e) = self.try_save_settings() {
            self.s[key] = old;
            return Err(e);
        }
        self.wake();
        Ok(())
    }

    pub fn moderate(&mut self, d: &Value) -> Result<()> {
        let time = now();
        let mut rows = self.s["request_bans"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        rows.retain(|r| active(r, time));
        if d["cmd"] == "user_unban" {
            rows.retain(|r| r["key"] != d["key"]);
        } else {
            let stale = text(
                "Запись устарела. Обновите список",
                "The entry changed. Reload the list.",
            );
            let (user, uid, platform) = if let Some(id) = d.get("hid") {
                let row = self
                    .log
                    .iter()
                    .find(|row| row["id"] == *id)
                    .context(stale)?;
                (
                    string(row, "user"),
                    string(row, "requester_id"),
                    source(string(row, "donation")),
                )
            } else if let Some(id) = d["eid"].as_u64() {
                let item = self
                    .current
                    .iter()
                    .chain(&self.orders)
                    .find(|e| e.id == id && e.is_request())
                    .context(stale)?;
                (
                    item.user.as_str(),
                    item.requester_id.as_str(),
                    item.platform(),
                )
            } else {
                (string(d, "name").trim().trim_start_matches('@'), "", "*")
            };
            let minutes = d["minutes"].as_u64().context(stale)?;
            ensure!(
                minutes <= 525600
                    && !user.trim().is_empty()
                    && user != "?"
                    && user.chars().count() <= 100,
                text(
                    "Проверьте имя и срок блокировки",
                    "Check the name and duration"
                )
            );
            rows.retain(|r| r["source"] != platform || !same_user(r, user, uid, platform));
            ensure!(
                rows.len() < 2048,
                text("Список блокировок заполнен", "The blocklist is full")
            );
            let until = if minutes == 0 { 0 } else { time + minutes * 60 };
            rows.push(json!({"key":rand::random::<u64>().to_string(),"uid":uid,"name":user,"source":platform,"until":until}));
        }
        self.save_field("request_bans", Value::Array(rows))?;
        self.log_rev += 1;
        Ok(())
    }

    pub(super) fn check_viewer(&self, item: &Entry) -> Result<()> {
        let time = now();
        ensure!(
            !self.s["request_bans"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| active(r, time)
                    && same_user(r, &item.user, &item.requester_id, item.platform())),
            text(
                "Заказы для этого зрителя заблокированы",
                "This viewer cannot request songs"
            )
        );
        Ok(())
    }

    pub fn prepare_redemption(
        &mut self,
        oid: &str,
        user_id: Option<&str>,
        reward: &str,
        query: String,
    ) -> Result<(String, Option<(String, Audience)>)> {
        let item = self.checking.get_mut(oid).context("missing order")?;
        item.requester_id = user_id.unwrap_or("").chars().take(64).collect();
        self.check_viewer(&self.checking[oid])?;
        let r = &self.s["interaction"]["roulette"];
        if r["points"] == true
            && ((!reward.is_empty() && r["reward"] == reward)
                || (string(r, "reward").is_empty() && roulette_trigger(&self.s, &query, "points")))
        {
            let role = Audience::points(r).context("invalid roulette audience")?;
            let check =
                (role != Audience::All).then(|| (self.checking[oid].requester_id.clone(), role));
            return Ok((self.spin()?, check));
        }
        Ok((query, None))
    }

    pub(super) fn spin(&self) -> Result<String> {
        use rand::seq::IteratorRandom;
        let r = &self.s["interaction"]["roulette"];
        let list = self.lib.get(string(r, "playlist")).context(text(
            "Выберите плейлист для рулетки",
            "Choose a roulette playlist",
        ))?;
        let skip = self.queued_keys();
        let recent: HashSet<_> = self
            .previous
            .iter()
            .rev()
            .take(r["avoid"].as_u64().unwrap_or(5).min(MAX_AVOID as u64) as usize)
            .map(Entry::key)
            .collect();
        let block = store::Blacklist::new(&self.s);
        let mut pool = Vec::new();
        let mut backup = Vec::new();
        for track in list.tracks.iter() {
            let url = string(track, "url");
            let key = url_key(url);
            if skip.contains(&key)
                || music::allow(url, &self.s).is_err()
                || block.reason(track).is_some()
            {
                continue;
            }
            if recent.contains(&key) {
                backup.push(url);
            } else {
                pool.push(url);
            }
        }
        if pool.is_empty() {
            pool = backup;
        }
        pool.into_iter()
            .choose(&mut rand::rng())
            .map(str::to_owned)
            .context(text(
                "В рулетке нет доступных треков",
                "No eligible tracks in this playlist",
            ))
    }

    pub(super) fn request_delay(&self) -> Option<f64> {
        if self.paused || self.reconnecting {
            return None;
        }
        if self.immediate().is_some() {
            return Some(0.);
        }
        let Some(cur) = &self.current else {
            return Some(0.);
        };
        (cur.duration() > 0.).then(|| (cur.duration() - self.elapsed()).max(0.))
    }

    pub(super) fn after_request(before: Option<f64>, item: &Entry) -> Option<f64> {
        (item.duration() > 0.).then_some(before? + (item.duration() - item.resume_at).max(0.))
    }

    pub fn chat_track(&self) -> Option<u64> {
        self.current.as_ref().map(|_| self.track_epoch)
    }

    pub fn chat_response(
        &mut self,
        action: &str,
        template: &str,
        user: &str,
        uid: &str,
    ) -> Option<String> {
        let mut eta = self.request_delay();
        let mut when = None;
        let mut titles = Vec::new();
        let mut count = 0;
        for item in self.orders.iter().filter(|e| e.is_request()) {
            count += 1;
            if titles.len() < 3 {
                titles.push(
                    string(&item.meta, "title")
                        .chars()
                        .take(70)
                        .collect::<String>(),
                );
            }
            if when.is_none()
                && matches!(item.origin, Origin::Order(_))
                && (if item.requester_id.is_empty() {
                    item.user.eq_ignore_ascii_case(user)
                } else {
                    item.requester_id == uid
                })
            {
                when = Some((count, eta));
            }
            eta = Self::after_request(eta, item);
        }
        let cur = self.current.as_ref();
        let title = cur.map_or("", |t| string(&t.meta, "title"));
        let artist = cur.map_or("", |t| string(&t.meta, "artist"));
        // Public catalogue URLs only. Do not copy private shares or URL parameters.
        let link = cur
            .and_then(|t| music::jam::seed(t.url(), &self.s).ok())
            .unwrap_or_default();
        let queue = titles.join(" • ");
        let (position, delay) = when.unwrap_or((0, None));
        let delay = delay
            .map(|n| format!("{}:{:02}", n.ceil() as u64 / 60, n.ceil() as u64 % 60))
            .unwrap_or_else(|| "—".into());
        let reply = match action {
            "skip" if cur.is_some() => text("Трек пропущен", "Track skipped"),
            "when" if when.is_none() => {
                text("У вас нет треков в очереди", "You have no songs waiting")
            }
            "when" => text(
                "Ваш заказ №{position}, примерно через {eta}",
                "Your request is #{position}, ETA {eta}",
            ),
            "queue" if count == 0 => text("Очередь пуста", "No requests waiting"),
            "queue" => text(
                "Заказов в очереди {count} • {queue}",
                "{count} requests waiting • {queue}",
            ),
            "reply" => template,
            "track" | "link" | "skip" if cur.is_none() => {
                text("Сейчас ничего не играет", "Nothing playing")
            }
            "link" if link.is_empty() => {
                text("Публичная ссылка недоступна", "Public link unavailable")
            }
            "link" => "{title} {link}",
            "track" => "{title} {artist}",
            _ => return None,
        };
        let format = if !template.is_empty()
            && (action != "when" || when.is_some())
            && (action != "link" || !link.is_empty())
        {
            template
        } else {
            reply
        };
        let count = count.to_string();
        let position = position.to_string();
        let fields = [
            ("user", user),
            ("artist", artist),
            ("title", title),
            ("link", link.as_str()),
            ("count", &count),
            ("queue", &queue),
            ("position", &position),
            ("eta", &delay),
        ];
        let mut message = String::new();
        let mut parts = format.split('{');
        message.push_str(parts.next().unwrap_or(""));
        for part in parts {
            if let Some((key, tail)) = part.split_once('}')
                && let Some((_, value)) = fields.iter().find(|(k, _)| *k == key)
            {
                message.push_str(value);
                message.push_str(tail);
            } else {
                message.push('{');
                message.push_str(part);
            }
        }
        if action == "skip"
            && let Some(eid) = cur.map(|c| c.id)
        {
            self.command(&json!({"cmd":"skip","instance":self.instance,"eid":eid}))?;
            self.wake();
        }
        let clean = message.split_whitespace().collect::<Vec<_>>().join(" ");
        (!clean.is_empty()).then(|| format!("♫ {}", clean.chars().take(440).collect::<String>()))
    }
}

impl Entry {
    fn platform(&self) -> &str {
        match &self.origin {
            Origin::Donation(d) => source(&d.label),
            _ => "Twitch",
        }
    }
}
