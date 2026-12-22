//! Chat events carry badges. Point redemptions carry only a Twitch user ID.
use super::Api;
use anyhow::{Result, ensure};
use reqwest::Method;
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::time::{Duration, timeout};

const FOLLOWS: &str = "moderator:read:followers";
const VIPS: &str = "channel:read:vips";
const SUBS: &str = "channel:read:subscriptions";
const MODS: &str = "moderation:read";

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Audience {
    All,
    Owner,
    Mods,
    Vip,
    Subscribers,
    SubsOrMods,
    Followers(u64),
}

impl Audience {
    pub fn parse(rule: &Value) -> Option<Self> {
        let days = rule.get("follow_days").map_or(Some(0), Value::as_u64)?;
        if days > 3650 {
            return None;
        }
        Some(match rule["access"].as_str()? {
            "all" => Self::All,
            "owner" => Self::Owner,
            "mods" => Self::Mods,
            "vip" => Self::Vip,
            "subscribers" => Self::Subscribers,
            "subs" => Self::SubsOrMods,
            "followers" => Self::Followers(days),
            _ => return None,
        })
    }

    pub fn points(rule: &Value) -> Option<Self> {
        if rule.get("access").is_none() && rule.get("follow_days").is_none() {
            Some(Self::All)
        } else {
            Self::parse(rule)
        }
    }
}

pub(crate) fn scopes(config: &Value) -> Vec<&'static str> {
    let mut list = Vec::new();
    let r = &config["roulette"];
    if r["points"] == true {
        match Audience::points(r) {
            Some(Audience::Followers(_)) => list.push(FOLLOWS),
            Some(Audience::Vip) => list.push(VIPS),
            Some(Audience::Subscribers) => list.push(SUBS),
            Some(Audience::Mods) => list.push(MODS),
            Some(Audience::SubsOrMods) => list.extend([SUBS, MODS]),
            _ => {}
        }
    }
    if config["enabled"] == true
        && !list.contains(&FOLLOWS)
        && config["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|r| r["on"] == true && r["access"] == "followers")
    {
        list.push(FOLLOWS);
    }
    list
}

fn follows(row: &Value, days: u64, now: OffsetDateTime) -> bool {
    row["followed_at"]
        .as_str()
        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
        .is_some_and(|start| (now - start).whole_seconds() >= (days * 86400) as i64 && now >= start)
}

impl Api {
    async fn member(&self, path: &str, uid: &str, days: Option<u64>) -> Result<bool> {
        let res = timeout(
            Duration::from_secs(5),
            self.request(
                Method::GET,
                path,
                &[("broadcaster_id", &self.bid), ("user_id", uid)],
                Value::Null,
            ),
        )
        .await??;
        let rows = res["data"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("missing Twitch data"))?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
        let now = OffsetDateTime::from_unix_timestamp_nanos(now.as_nanos() as i128)?;
        Ok(rows
            .iter()
            .any(|row| row["user_id"] == uid && days.is_none_or(|d| follows(row, d, now))))
    }

    pub(super) async fn allowed(
        &self,
        audience: Audience,
        uid: &str,
        badges: Option<&Value>,
    ) -> Result<bool> {
        if audience == Audience::All {
            return Ok(true);
        }
        if uid.is_empty() {
            return Ok(false);
        }
        if uid == self.bid {
            return Ok(true);
        }
        if let Audience::Followers(days) = audience {
            return self.member("/channels/followers", uid, Some(days)).await;
        }
        if let Some(badges) = badges {
            let has = |name: &str| {
                badges
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|b| b["set_id"] == name)
            };
            return Ok(match audience {
                Audience::Vip => has("vip"),
                Audience::Mods => has("moderator"),
                Audience::Subscribers | Audience::SubsOrMods => {
                    has("subscriber")
                        || has("founder")
                        || (audience == Audience::SubsOrMods && has("moderator"))
                }
                _ => false,
            });
        }
        match audience {
            Audience::Vip => self.member("/channels/vips", uid, None).await,
            Audience::Mods => self.member("/moderation/moderators", uid, None).await,
            Audience::Subscribers => self.member("/subscriptions", uid, None).await,
            Audience::SubsOrMods => Ok(self.member("/subscriptions", uid, None).await?
                || self.member("/moderation/moderators", uid, None).await?),
            _ => Ok(false),
        }
    }

    pub(super) async fn check_spin(&self, check: Option<(String, Audience)>) -> Result<()> {
        if let Some((uid, role)) = check {
            let allowed = self.allowed(role, &uid, None).await.map_err(|_| {
                anyhow::anyhow!(crate::i18n::text(
                    "Не удалось проверить роль Twitch для рулетки. Проверьте права доступа",
                    "Could not verify the Twitch role for roulette. Check permissions"
                ))
            })?;
            ensure!(
                allowed,
                crate::i18n::text(
                    "Рулетка недоступна для этой роли Twitch",
                    "This Twitch role cannot spin the roulette"
                )
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::Query, routing::get};
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn days_are_full_24_hour_periods_and_scopes_are_opt_in() {
        let now = OffsetDateTime::parse("2026-01-08T12:00:00Z", &Rfc3339).unwrap();
        assert!(follows(
            &json!({"followed_at":"2026-01-01T12:00:00Z"}),
            7,
            now
        ));
        assert!(!follows(
            &json!({"followed_at":"2026-01-01T12:00:01Z"}),
            7,
            now
        ));
        assert!(!follows(&json!({"followed_at":"oops"}), 0, now));
        let mut c = json!({"enabled":false,"commands":[{"on":true,"access":"followers"}],"roulette":{"access":"vip"}});
        assert!(scopes(&c).is_empty());
        c["enabled"] = json!(true);
        c["roulette"]["points"] = json!(true);
        assert_eq!(scopes(&c), vec![VIPS, FOLLOWS]);
        c["roulette"]["access"] = json!("followers");
        assert_eq!(scopes(&c), vec![FOLLOWS]);
        assert!(Audience::parse(&json!({"access":"followers","follow_days":-1})).is_none());
    }

    #[tokio::test]
    async fn badges_and_server_roles_are_bound_to_twitch_ids() {
        let dir = tempfile::tempdir().unwrap();
        let lookup = |Query(q): Query<HashMap<String, String>>| async move {
            assert_eq!(q["broadcaster_id"], "account");
            Json(json!({"data":[{"user_id":"a","followed_at":"2020-03-01T00:00:00Z"}]}))
        };
        let routes = Router::new()
            .route("/channels/followers", get(lookup))
            .route("/channels/vips", get(lookup))
            .route("/subscriptions", get(lookup))
            .route("/moderation/moderators", get(lookup));
        let (_, api) = crate::twitch::tests::mock_twitch(dir.path(), routes)
            .await
            .unwrap();
        for role in [
            Audience::Vip,
            Audience::Subscribers,
            Audience::Mods,
            Audience::Followers(7),
        ] {
            assert!(api.check_spin(Some(("a".into(), role))).await.is_ok());
            assert!(api.check_spin(Some(("b".into(), role))).await.is_err());
        }
        let badges = json!([{"set_id":"vip"},{"set_id":"founder"}]);
        assert!(
            api.allowed(Audience::Vip, "b", Some(&badges))
                .await
                .unwrap()
        );
        assert!(
            api.allowed(Audience::Subscribers, "b", Some(&badges))
                .await
                .unwrap()
        );
        assert!(
            !api.allowed(Audience::Followers(1), "b", Some(&badges))
                .await
                .unwrap()
        );
        assert!(
            !api.allowed(Audience::Mods, "b", Some(&badges))
                .await
                .unwrap()
        );
        assert!(
            api.allowed(Audience::Owner, "account", Some(&badges))
                .await
                .unwrap()
        );
    }
}
