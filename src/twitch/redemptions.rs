//! A redemption stays pending until Helix confirms its final status.
use super::{Api, REWARDS, Twitch};
use anyhow::{Result, ensure};
use reqwest::Method;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tokio::time::sleep;

pub(super) struct Pending {
    pub rid: String,
    pub answer: Option<bool>,
}

impl Twitch {
    pub(super) fn reserve(&self, oid: &str, rid: &str) -> bool {
        let mut state = self.state.lock();
        if oid.is_empty() || state.pending.contains_key(oid) || state.seen.contains(oid) {
            return false;
        }
        state.pending.insert(
            oid.into(),
            Pending {
                rid: rid.into(),
                answer: None,
            },
        );
        true
    }

    pub fn answer(&self, oid: &str, ok: bool) {
        let mut state = self.state.lock();
        if let Some(p) = state.pending.get_mut(oid)
            && p.answer.is_none()
        {
            p.answer = Some(ok);
            self.send_answers.notify_one();
        }
    }

    fn confirm(&self, oid: &str, accepted: bool) {
        {
            let mut s = self.state.lock();
            s.pending.remove(oid);
            if s.seen.insert(oid.to_owned()) {
                s.recent.push_back(oid.to_owned());
                if s.recent.len() > 4096
                    && let Some(old) = s.recent.pop_front()
                {
                    s.seen.remove(&old);
                }
            }
        }
        self.engine.lock().confirm_order(oid, accepted);
    }

    fn confirmed_rows(&self, ids: &[String], rows: Vec<Value>) -> Vec<String> {
        let mut missing: HashSet<_> = ids.iter().cloned().collect();
        for row in rows {
            let Some(id) = row["id"].as_str() else {
                continue;
            };
            let accepted = match row["status"].as_str() {
                Some("FULFILLED") => true,
                Some("CANCELED") => false,
                _ => continue,
            };
            if missing.remove(id) {
                self.confirm(id, accepted);
            }
        }
        missing.into_iter().collect()
    }

    async fn submit(&self, api: &Api, rid: &str, ids: &[String], played: bool) -> Result<()> {
        let rows = api.redemptions(rid, ids, Some(played)).await?;
        let missing = self.confirmed_rows(ids, rows);
        if !missing.is_empty() {
            // Successful PATCH responses can omit redemptions already processed by Twitch.
            let rows = api.redemptions(rid, &missing, None).await?;
            ensure!(
                self.confirmed_rows(&missing, rows).is_empty(),
                "Twitch не подтвердил ответ на заказ"
            );
        }
        Ok(())
    }

    pub(super) async fn drain_answers(&self, api: &Api) {
        let mut delay = 1;
        loop {
            let mut groups: HashMap<_, Vec<_>> = HashMap::new();
            for (id, p) in &self.state.lock().pending {
                if let Some(answer) = p.answer {
                    groups
                        .entry((p.rid.clone(), answer))
                        .or_default()
                        .push(id.clone());
                }
            }
            let mut failure = None;
            for ((rid, played), ids) in groups {
                for batch in ids.chunks(50) {
                    if let Err(e) = self.submit(api, &rid, batch, played).await {
                        failure = Some(e);
                    }
                }
            }
            let Some(e) = failure else { return };
            if delay == 1 {
                self.notice(format!(
                    "Не удалось подтвердить заказы. Повторю автоматически. {e}"
                ));
            }
            sleep(Duration::from_secs(delay)).await;
            delay = (delay * 2).min(30);
        }
    }

    pub(super) async fn send_loop(&self, api: &Api) {
        loop {
            self.send_answers.notified().await;
            self.drain_answers(api).await;
        }
    }

    // Before the first subscription restore outstanding decisions. Other purchases
    // made while the player was off still get the usual refund.
    pub(super) async fn restore(&self, api: &Api) -> Result<()> {
        let mut saved: HashMap<_, _> = self.engine.lock().pending_answers().into_iter().collect();
        let rewards = self.ids();
        for rid in &rewards {
            for event in api.unfulfilled(rid).await? {
                if let Some(id) = event["id"].as_str() {
                    let answer = saved.remove(id).unwrap_or(false);
                    if self.reserve(id, rid) {
                        self.answer(id, answer);
                    }
                }
            }
        }
        // If a reply was lost after the server committed it, look up the exact
        // redemption. Absence from the unfulfilled list is not proof of a refund.
        let mut ids: Vec<_> = saved.into_keys().collect();
        for rid in &rewards {
            let mut missing = Vec::new();
            for batch in ids.chunks(50) {
                let rows = api.redemptions(rid, batch, None).await?;
                missing.extend(self.confirmed_rows(batch, rows));
            }
            ids = missing;
        }
        Ok(())
    }

    fn has_pending(&self, rid: &str) -> bool {
        self.state.lock().pending.values().any(|p| p.rid == rid)
    }

    pub(super) async fn delete_reward(&self, api: &Api, rid: &str) -> Result<()> {
        const WAIT: &str = "Сначала дождитесь выполнения или возврата всех заказов по этой награде";
        ensure!(!self.has_pending(rid), WAIT);
        let query = [("broadcaster_id", api.bid.as_str()), ("id", rid)];
        // Deleting a reward auto-fulfills outstanding purchases. Prevent new
        // ones between the last Helix check and DELETE.
        let enabled = self
            .state
            .lock()
            .rewards
            .iter()
            .any(|r| r["id"] == rid && r["is_enabled"] != false);
        if enabled {
            api.request(Method::PATCH, REWARDS, &query, json!({"is_enabled":false}))
                .await?;
        }
        let result = async {
            ensure!(
                api.unfulfilled(rid).await?.is_empty() && !self.has_pending(rid),
                WAIT
            );
            api.request(Method::DELETE, REWARDS, &query, Value::Null)
                .await?;
            Ok(())
        }
        .await;
        if enabled
            && result.is_err()
            && let Err(e) = api
                .request(Method::PATCH, REWARDS, &query, json!({"is_enabled":true}))
                .await
        {
            self.notice(format!("Проверьте, включена ли награда: {e}"));
        }
        result
    }
}
