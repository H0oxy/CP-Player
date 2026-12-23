//! Keep a complete rescue copy if the primary file cannot be replaced.
//! Never overwrite an unreadable history with an empty list.
use super::*;
use crate::twitch::{Decision, Reward};
use std::fs;

fn decision(row: &Value) -> Decision {
    // Older players only saved the redemption ID.
    let reward = match (row["broadcaster_id"].as_str(), row["reward_id"].as_str()) {
        (Some(bid), Some(rid)) => Some(Reward {
            broadcaster_id: bid.to_owned(),
            reward_id: rid.to_owned(),
        }),
        _ => None,
    };
    Decision {
        played: row["decision"] == "played",
        reward,
    }
}

fn read_rows(path: &Path) -> Result<Option<VecDeque<Value>>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let rows: VecDeque<Value> = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(
        rows.iter().all(|v| v.is_object()
            && v["id"].as_u64().is_some_and(|n| n < (1u64 << 53))
            && v["status"].is_string()
            && (v["status"] != "pending"
                || (!string(v, "oid").is_empty()
                    && matches!(string(v, "decision"), "played" | "refund" | "refused")))),
        crate::i18n::text("Неверная запись в истории", "Invalid history entry")
    );
    Ok(Some(rows))
}

impl Engine {
    // Never replay the viewer's identity, payment or redemption decision.
    pub fn history_track(&self, d: &Value) -> Option<Value> {
        if d["instance"] != self.instance {
            return None;
        }
        match (d.get("hid"), d.get("session")) {
            (Some(hid), None) => {
                let row = self.log.iter().find(|row| row["id"] == *hid)?;
                let url = row["url"].as_str().filter(|s| !s.is_empty())?;
                Some(
                    json!({"url":url,"title":row["title"],"artist":row["artist"],
                    "thumbnail":row["thumbnail"],"duration":row["duration"]}),
                )
            }
            (None, Some(id)) => {
                self.airtime_track(id.as_str()?, d["index"].as_u64()?.try_into().ok()?)
            }
            _ => None,
        }
    }

    pub(super) fn play_history(&mut self, d: &Value) -> Value {
        let Some(meta) = self.history_track(d) else {
            return json!({"error":crate::i18n::text("Нет в истории", "Not in history")});
        };
        if let Err(err) = music::allow(string(&meta, "url"), &self.s) {
            return json!({"error":err.to_string()});
        }
        let item = match self.manual_entry(meta) {
            Ok(item) => item,
            Err(error) => return error,
        };
        if self.playback.live() {
            self.arm(Mode::History, item);
        } else {
            self.play_selected(item);
        }
        json!({})
    }

    pub(super) fn load_history(&mut self) {
        let saved = read_rows(&self.dir.join("history.pending.json")).and_then(|rescue| {
            if let Some(rows) = rescue {
                self.history_dirty = true;
                Ok(rows)
            } else {
                Ok(read_rows(&self.dir.join("history.json"))?.unwrap_or_default())
            }
        });
        match saved {
            Ok(mut rows) => {
                self.history_blocked = false;
                Self::trim_history(&mut rows);
                self.next_id = self.next_id.max(
                    rows.iter()
                        .filter_map(|v| v["id"].as_u64())
                        .max()
                        .unwrap_or_default()
                        .saturating_add(1),
                );
                self.log = rows;
                self.log_rev += 1;
                self.retry_history();
            }
            Err(err) => {
                if !self.history_blocked {
                    self.notice(crate::tr!(
                        "Не удалось прочитать историю заказов. Восстановление Twitch приостановлено: {err}",
                        "Could not read request history. Twitch recovery paused: {err}"
                    ));
                }
                self.history_blocked = true;
            }
        }
    }

    pub fn history_available(&mut self) -> bool {
        if self.history_blocked {
            self.load_history();
        }
        !self.history_blocked
    }

    fn persist_history(&self) -> Result<()> {
        let path = self.dir.join("history.json");
        let rescue = self.dir.join("history.pending.json");
        // Once present, the rescue copy is authoritative across a crash.
        let recovering = rescue.try_exists()?;
        if recovering {
            store::write_compact_json(&rescue, &self.log)?;
        }
        if let Err(e) = store::write_compact_json(&path, &self.log) {
            if !recovering {
                store::write_compact_json(&rescue, &self.log).context(crate::i18n::text(
                    "Не удалось записать и резервную копию. Решения пока только в памяти",
                    "Could not save the backup either. Request decisions are only in memory",
                ))?;
            }
            return Err(e.context(crate::i18n::text(
                "Решения в history.pending.json",
                "Request decisions saved to history.pending.json",
            )));
        }
        if recovering {
            fs::remove_file(rescue)?;
        }
        Ok(())
    }

    pub(super) fn save_history(&mut self) {
        Self::trim_history(&mut self.log);
        self.log_rev += 1;
        if self.history_blocked {
            return;
        }
        let was_dirty = self.history_dirty;
        match self.persist_history() {
            Ok(()) => self.history_dirty = false,
            Err(e) => {
                self.history_dirty = true;
                if !was_dirty {
                    self.notice(crate::tr!(
                        "История заказов: {e:#}. Повторю запись автоматически",
                        "Request history: {e:#}. Saving will retry automatically"
                    ));
                }
            }
        }
    }

    pub fn retry_history(&mut self) {
        if self.history_dirty && !self.history_blocked {
            self.save_history();
        }
    }

    pub(super) fn pending_rows(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.log
            .iter()
            .filter(|v| v["status"] == "pending")
            .filter_map(|v| Some((v["oid"].as_str()?, v)))
    }

    pub(crate) fn pending_decisions(&self) -> HashMap<String, Decision> {
        self.pending_rows()
            .map(|(id, row)| (id.to_owned(), decision(row)))
            .collect()
    }

    pub(crate) fn pending_decision(&self, oid: &str) -> Option<Decision> {
        self.pending_rows()
            .find(|(id, _)| *id == oid)
            .map(|(_, row)| decision(row))
    }

    pub fn unconfirmed(&mut self, ids: &HashSet<&str>) -> bool {
        let mut changed = false;
        for row in self
            .log
            .iter_mut()
            .filter(|r| r["status"] == "pending" && ids.contains(string(r, "oid")))
        {
            row["status"] = json!("unconfirmed");
            row["reason"] = json!(crate::i18n::text(
                "Награда удалена. Twitch не подтвердил решение по баллам",
                "Reward deleted. Twitch did not confirm the points transaction"
            ));
            changed = true;
        }
        if changed {
            self.save_history();
        }
        changed
    }

    pub fn offline_refund(&mut self, oid: &str, user: &str, text: &str, reward: Option<Reward>) {
        if self.log.iter().any(|r| r["oid"] == oid) {
            return;
        }
        let mut item = self.entry(
            Origin::Order(oid.to_owned()),
            json!({"title":text}),
            user.into(),
        );
        item.reward = reward;
        self.record(
            "refund",
            &item,
            crate::i18n::text(
                "Заказ получен вне сеанса",
                "Request received outside the session",
            ),
        );
        self.save_history();
    }
}
