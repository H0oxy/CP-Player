//! A redemption stays pending until Helix confirms its final status.
use super::{Api, REWARDS, Reward, Twitch};
use anyhow::{Result, ensure};
use futures_util::{StreamExt, stream};
use reqwest::Method;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tokio::time::{sleep, timeout};

pub(super) struct Pending {
    pub rid: String,
    pub answer: Option<bool>,
    pub cancel: Option<std::sync::Arc<tokio::sync::Notify>>,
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
                cancel: None,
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

    fn forget(&self, oid: &str) -> Option<Pending> {
        let mut s = self.state.lock();
        let pending = s.pending.remove(oid);
        if s.seen.insert(oid.to_owned()) {
            s.recent.push_back(oid.to_owned());
            if s.recent.len() > 4096
                && let Some(old) = s.recent.pop_front()
            {
                s.seen.remove(&old);
            }
        }
        pending
    }

    pub(super) fn confirm(&self, oid: &str, accepted: bool) {
        let pending = self.forget(oid);
        if !accepted && let Some(cancel) = pending.and_then(|p| p.cancel) {
            cancel.notify_one();
        }
        self.engine.lock().external_status(oid, accepted);
    }

    fn confirmed_rows(&self, ids: &[String], rows: &[Value]) -> Vec<String> {
        let mut missing: HashSet<_> = ids.iter().cloned().collect();
        for row in rows {
            let Some(id) = row["id"].as_str() else {
                continue;
            };
            let accepted = match row["status"].as_str() {
                Some("FULFILLED" | "fulfilled") => true,
                Some("CANCELED" | "canceled") => false,
                _ => continue,
            };
            if missing.remove(id) {
                self.confirm(id, accepted);
            }
        }
        missing.into_iter().collect()
    }

    fn unconfirmed<'a>(&self, ids: impl Iterator<Item = &'a String>) {
        let ids: HashSet<_> = ids.map(String::as_str).collect();
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            self.forget(id);
        }
        let changed = self.engine.lock().unconfirmed(&ids);
        if changed {
            self.notice(crate::i18n::text(
                "Награда удалена. Twitch не подтвердил списание или возврат баллов",
                "Reward deleted. Twitch did not confirm whether points were charged or refunded",
            ));
        }
    }

    async fn submit(&self, api: &Api, rid: &str, ids: &[String], played: bool) -> Result<()> {
        let rows = api.redemptions(rid, ids, Some(played)).await?;
        let missing = self.confirmed_rows(ids, &rows);
        if !missing.is_empty() {
            // Successful PATCH responses can omit redemptions already processed by Twitch.
            let rows = api.redemptions(rid, &missing, None).await?;
            let missing = self.confirmed_rows(&missing, &rows);
            if !missing.is_empty() {
                ensure!(
                    api.reward(rid).await?.is_none(),
                    crate::i18n::text(
                        "Twitch не подтвердил ответ на заказ",
                        "Twitch did not confirm the request status"
                    )
                );
                self.unconfirmed(missing.iter());
            }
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
            let mut sends = stream::iter(groups)
                .map(|((rid, played), ids)| async move {
                    let mut result = Ok(());
                    for batch in ids.chunks(50) {
                        if let Err(e) = self.submit(api, &rid, batch, played).await {
                            result = Err(e);
                        }
                    }
                    result
                })
                .buffer_unordered(4);
            while let Some(result) = sends.next().await {
                if let Err(e) = result {
                    failure = Some(e);
                }
            }
            let Some(e) = failure else { return };
            if delay == 1 {
                self.notice(crate::tr!(
                    "Не удалось подтвердить заказы. Повторю автоматически. {e}",
                    "Could not confirm requests. Retrying automatically. {e}"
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

    // Each reward gets its own request and deadline. Keep scanning the rest
    // when a reward is gone, slow, or temporarily unavailable.
    pub(super) async fn scan(&self, api: &Api) -> (Vec<Value>, bool) {
        let saved = self.engine.lock().pending_decisions();
        let mut checks: HashMap<String, HashSet<String>> = HashMap::new();
        let mut legacy = Vec::new();
        for (id, decision) in &saved {
            match &decision.reward {
                Some(reward) if reward.broadcaster_id == api.bid => {
                    checks
                        .entry(reward.reward_id.clone())
                        .or_default()
                        .insert(id.clone());
                }
                None => legacy.push(id.clone()),
                _ => {}
            }
        }
        for (id, p) in &self.state.lock().pending {
            if p.answer.is_none() && !saved.contains_key(id) {
                checks.entry(p.rid.clone()).or_default().insert(id.clone());
            }
        }
        let linked: HashSet<_> = self.ids().into_iter().collect();
        for rid in &linked {
            checks.entry(rid.clone()).or_default();
        }
        let mut rewards = stream::iter(checks)
            .map(|(rid, pending)| {
                let linked = linked.contains(&rid);
                let legacy = if linked { &legacy[..] } else { &[] };
                let saved = &saved;
                async move {
                    let scan = async {
                        // The manageable list can omit an existing reward. Only a
                        // complete list for its owner can confirm a deletion.
                        let listed = if linked {
                            Some(api.unfulfilled(&rid).await)
                        } else {
                            None
                        };
                        let mut rows = match listed {
                            Some(Ok(rows)) => rows,
                            _ if api.reward(&rid).await?.is_none() => {
                                self.state.lock().rewards.retain(|row| row["id"] != rid);
                                // Only the saved IDs scoped to this reward. Live
                                // orders and legacy history stay untouched.
                                self.unconfirmed(
                                    pending.iter().filter(|id| saved.contains_key(*id)),
                                );
                                return Ok((vec![], false));
                            }
                            Some(Err(e)) => return Err(e),
                            // Recover saved decisions without admitting new purchases
                            // from a reward no longer linked to this player.
                            None => vec![],
                        };
                        let open: HashSet<_> =
                            rows.iter().filter_map(|row| row["id"].as_str()).collect();
                        // A missing row is not a cancellation. Ask for its exact status,
                        // including replies whose acknowledgement was lost on shutdown.
                        let ids: Vec<_> = pending
                            .iter()
                            .chain(legacy)
                            .filter(|id| !open.contains(id.as_str()))
                            .cloned()
                            .collect();
                        let mut incomplete = false;
                        for batch in ids.chunks(50) {
                            let Ok(statuses) = api.redemptions(&rid, batch, None).await else {
                                return Ok((rows, true));
                            };
                            let missing = self.confirmed_rows(batch, &statuses);
                            for id in missing {
                                let open = statuses.iter().find(|row| {
                                    row["id"] == id
                                        && matches!(
                                            row["status"].as_str(),
                                            Some("UNFULFILLED" | "unfulfilled")
                                        )
                                });
                                match open {
                                    Some(row) if saved.contains_key(&id) => rows.push(row.clone()),
                                    // An unknown legacy ID could belong to any channel.
                                    None if pending.contains(&id) => incomplete = true,
                                    _ => {}
                                }
                            }
                        }
                        Ok::<_, anyhow::Error>((rows, incomplete))
                    };
                    let result = timeout(Duration::from_secs(6), scan).await;
                    (rid, result)
                }
            })
            .buffer_unordered(8);
        let mut missed = Vec::new();
        let mut retry = false;
        while let Some((rid, result)) = rewards.next().await {
            let Ok(Ok((rows, incomplete))) = result else {
                retry = true;
                continue;
            };
            retry |= incomplete;
            let offline = self.state.lock().restoring.remove(&rid);
            for row in rows {
                let Some(id) = row["id"].as_str() else {
                    continue;
                };
                if let Some(decision) = saved.get(id) {
                    if decision.matches(api, &rid) && self.reserve(id, &rid) {
                        self.answer(id, decision.played);
                    }
                } else if offline {
                    if self.reserve(id, &rid) {
                        let (user, text) = super::eventsub::viewer(&row);
                        self.engine.lock().offline_refund(
                            id,
                            &user,
                            &text,
                            Some(Reward::new(api, &rid)),
                        );
                        self.answer(id, false);
                    }
                } else {
                    missed.push(row);
                }
            }
        }
        (missed, retry)
    }

    pub(super) async fn restore(&self, api: &Api) -> Result<()> {
        ensure!(
            self.engine.lock().history_available(),
            crate::i18n::text(
                "Не удалось прочитать историю заказов. Восстановление приостановлено",
                "Could not read request history. Recovery paused"
            )
        );
        let ids = self.ids();
        self.state.lock().restoring.extend(ids);
        let (_, retry) = self.scan(api).await;
        if retry {
            self.notice(crate::i18n::text(
                "Некоторые награды не удалось восстановить, повторю сверку после подключения",
                "Could not recover some rewards. Retrying after reconnecting",
            ));
        }
        Ok(())
    }

    fn has_pending(&self, rid: &str) -> bool {
        self.state.lock().pending.values().any(|p| p.rid == rid)
    }

    pub(super) async fn delete_reward(&self, api: &Api, rid: &str) -> Result<()> {
        let wait = crate::i18n::text(
            "Сначала дождитесь выполнения или возврата всех заказов по этой награде",
            "Wait until all requests for this reward have been fulfilled or refunded",
        );
        ensure!(!self.has_pending(rid), wait);
        let query = [("broadcaster_id", api.bid.as_str()), ("id", rid)];
        // Deleting a reward auto-fulfills outstanding purchases. Prevent new
        // ones between the last Helix check and DELETE.
        let enabled = self
            .state
            .lock()
            .rewards
            .iter()
            .any(|r| r["id"] == rid && r["is_enabled"] != false);
        let result = async {
            if enabled {
                api.request(Method::PATCH, REWARDS, &query, json!({"is_enabled":false}))
                    .await?;
            }
            ensure!(
                api.unfulfilled(rid).await?.is_empty() && !self.has_pending(rid),
                wait
            );
            api.request(Method::DELETE, REWARDS, &query, Value::Null)
                .await?;
            Ok(())
        }
        .await;
        if result.is_err() {
            // Either PATCH or DELETE can succeed even if its response is lost.
            match api.reward(rid).await {
                Ok(None) => return Ok(()),
                Ok(Some(row)) if row["is_enabled"] == true => return result,
                _ => {}
            }
            if enabled
                && let Err(e) = api
                    .request(Method::PATCH, REWARDS, &query, json!({"is_enabled":true}))
                    .await
            {
                self.notice(crate::tr!(
                    "Не удалось подтвердить включение награды. Проверьте её в Twitch: {e}",
                    "Could not confirm that the reward is enabled. Check it on Twitch: {e}"
                ));
                if let Some(row) = self
                    .state
                    .lock()
                    .rewards
                    .iter_mut()
                    .find(|r| r["id"] == rid)
                {
                    row["is_enabled"] = json!(false);
                }
            }
        }
        result
    }
}
