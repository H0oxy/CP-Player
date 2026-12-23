use super::credentials;
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex, Notify};
use tokio::time::{Instant, sleep};

// This scope covers both reads and writes, including the EventSub subscriptions.
const REWARD_SCOPE: &str = "channel:manage:redemptions";
pub(super) const REWARDS: &str = "/channel_points/custom_rewards";
const REDEMPTIONS: &str = "/channel_points/custom_rewards/redemptions";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClientIssue {
    MissingSecret,
    InvalidSecret,
    InvalidId,
}

impl ClientIssue {
    fn from_response(body: &Value) -> Option<Self> {
        // Never forward the OAuth body or arbitrary error text to the dock.
        ["message", "error_description", "error"]
            .iter()
            .find_map(|field| {
                let reason = body[*field]
                    .as_str()?
                    .trim()
                    .to_ascii_lowercase()
                    .replace('_', " ");
                match reason.as_str() {
                    "missing client secret" | "client secret is required" => {
                        Some(Self::MissingSecret)
                    }
                    "invalid client secret"
                    | "incorrect client secret"
                    | "client secret is invalid" => Some(Self::InvalidSecret),
                    "invalid client id" | "missing client id" => Some(Self::InvalidId),
                    _ => None,
                }
            })
    }
}

impl std::fmt::Display for ClientIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MissingSecret => crate::i18n::text(
                "Twitch требует Client Secret для обновления входа. Откройте настройки Twitch в плеере.",
                "Twitch requires a Client Secret to refresh your sign-in. Open Twitch settings in the player.",
            ),
            Self::InvalidSecret => crate::i18n::text(
                "Twitch отклонил Client Secret. Проверьте его в настройках Twitch.",
                "Twitch rejected the Client Secret. Check it in Twitch settings.",
            ),
            Self::InvalidId => crate::i18n::text(
                "Twitch отклонил Client ID. Проверьте ID приложения в настройках Twitch.",
                "Twitch rejected the Client ID. Check the app ID in Twitch settings.",
            ),
        })
    }
}

impl std::error::Error for ClientIssue {}

#[derive(Debug)]
pub(super) struct PointsUnavailable;

impl std::fmt::Display for PointsUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(
            "На этом канале недоступны баллы Twitch",
            "Twitch Channel Points are unavailable on this channel",
        ))
    }
}

impl std::error::Error for PointsUnavailable {}

#[derive(Clone)]
pub(super) struct Api {
    http: Client,
    oauth: String,
    helix: String,
    client_id: String,
    path: PathBuf,
    token: Arc<Mutex<Token>>,
    pub retry_save: Arc<Notify>,
    pub rotation: Arc<Mutex<()>>,
    check_after: Arc<AtomicU64>,
    pub bid: String,
    pub login: String,
    pub request_chat: bool,
    pub role_scopes: Vec<&'static str>,
    pub granted: Vec<String>,
    pub chat: bool,
}

struct Token {
    data: Value,
    dirty: bool,
}

impl Api {
    #[cfg(test)]
    pub fn mock(path: PathBuf, base: String) -> Result<Self> {
        Ok(Self {
            http: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()?,
            oauth: base.clone(),
            helix: base,
            ..Self::new("client".into(), path)?
        })
    }

    pub fn new(client_id: String, path: PathBuf) -> Result<Self> {
        let token = match credentials::read(&path)? {
            Some(data) => Token {
                data,
                dirty: path.try_exists()?,
            },
            None => {
                let data = credentials::legacy(&path)?.unwrap_or_default();
                Token {
                    dirty: !data.is_null(),
                    data,
                }
            }
        };
        Ok(Self {
            http: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(20))
                .build()?,
            oauth: "https://id.twitch.tv/oauth2".into(),
            helix: "https://api.twitch.tv/helix".into(),
            client_id,
            path,
            token: Arc::new(Mutex::new(token)),
            retry_save: Default::default(),
            rotation: Default::default(),
            check_after: Arc::new(AtomicU64::new(3600)),
            bid: String::new(),
            login: String::new(),
            request_chat: false,
            role_scopes: Vec::new(),
            granted: Vec::new(),
            chat: false,
        })
    }

    pub async fn has_token(&self) -> bool {
        self.token.lock().await.data["access_token"].is_string()
    }

    pub fn validation_delay(&self) -> Duration {
        Duration::from_secs(self.check_after.load(Ordering::Relaxed))
    }

    fn persist(&self, token: &mut Token) -> Result<()> {
        if token.dirty {
            credentials::save(&self.path, &token.data)?;
            token.dirty = false;
        }
        Ok(())
    }

    pub async fn flush(&self) -> Result<()> {
        self.persist(&mut *self.token.lock().await)
    }

    fn store(&self, token: &mut Token, data: Value, rotating: bool) -> Result<()> {
        let access = data["access_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context(crate::i18n::text(
                "Нет токена Twitch",
                "Missing Twitch token",
            ))?;
        let refresh = data["refresh_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                if rotating {
                    token.data["refresh_token"].as_str()
                } else {
                    None
                }
            });
        token.data = json!({
            "access_token": access,
            "refresh_token": refresh.unwrap_or(""),
            "obtained_at": SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs()
        });
        token.dirty = true;
        // A rotated refresh token cannot be requested again with the old one.
        // Keep this value in memory and retry just the local write.
        if self.persist(token).is_err() {
            self.retry_save.notify_one();
        }
        Ok(())
    }

    async fn identity(&self, access: &str) -> Result<Option<(String, String, Vec<String>)>> {
        if access.is_empty() {
            return Ok(None);
        }
        let res = self
            .http
            .get(format!("{}/validate", self.oauth))
            .header("Authorization", format!("OAuth {access}"))
            .send()
            .await
            .context(crate::i18n::text(
                "Нет связи с id.twitch.tv",
                "Cannot reach id.twitch.tv",
            ))?;
        if res.status() == StatusCode::UNAUTHORIZED {
            return Ok(None);
        }
        let d: Value = res.error_for_status()?.json().await?;
        // Malformed successful responses do not prove that access was revoked.
        let client = d["client_id"].as_str().context(crate::i18n::text(
            "Twitch не подтвердил Client ID",
            "Twitch did not confirm the Client ID",
        ))?;
        let scopes = d["scopes"].as_array().context(crate::i18n::text(
            "Twitch не подтвердил права приложения",
            "Twitch did not confirm the app permissions",
        ))?;
        if client != self.client_id || !scopes.iter().any(|v| v == REWARD_SCOPE) {
            return Ok(None);
        }
        // Validate hourly, and once more at expiry after a short final hour.
        // Only exchange the refresh token if Twitch actually rejects access.
        let next = d["expires_in"]
            .as_u64()
            .unwrap_or(3600)
            .saturating_add(1)
            .clamp(15, 3600);
        self.check_after.store(next, Ordering::Relaxed);
        let bid = d["user_id"].as_str().unwrap_or("");
        let login = d["login"].as_str().unwrap_or("");
        ensure!(
            !bid.is_empty() && !login.is_empty(),
            crate::i18n::text(
                "Twitch не подтвердил данные канала",
                "Twitch did not confirm the channel details"
            )
        );
        let granted = scopes
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        Ok(Some((bid.into(), login.into(), granted)))
    }

    async fn validate(&mut self) -> Result<bool> {
        let access = self.token.lock().await.data["access_token"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        if let Some((bid, login, granted)) = self.identity(&access).await? {
            self.chat = ["user:read:chat", "user:write:chat"]
                .iter()
                .all(|scope| granted.iter().any(|v| v == scope));
            self.granted = granted;
            self.bid = bid;
            self.login = login;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) async fn save_pending(&self) -> bool {
        self.token.lock().await.dirty
    }

    pub(super) async fn revalidate(&self) -> Result<bool> {
        let mut access = self.token.lock().await.data["access_token"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        for attempt in 0..2 {
            if let Some((bid, _, _)) = self.identity(&access).await? {
                return Ok(bid == self.bid);
            }
            if attempt != 0 || !self.refresh(Some(&access)).await? {
                break;
            }
            access = self.token.lock().await.data["access_token"]
                .as_str()
                .unwrap_or("")
                .to_owned();
        }
        Ok(false)
    }

    // Twitch may rotate the refresh token. Concurrent 401s must share the result.
    async fn refresh(&self, failed: Option<&str>) -> Result<bool> {
        let guard = self.rotation.clone().lock_owned().await;
        let token = self.token.clone().lock_owned().await;
        if failed.is_some_and(|old| token.data["access_token"] != old) {
            return Ok(true);
        }
        let Some(rt) = token.data["refresh_token"]
            .as_str()
            .filter(|v| !v.is_empty())
        else {
            return Ok(false);
        };
        let secret = credentials::secret(&self.path, &self.client_id)?;
        let mut fields = vec![
            ("client_id", self.client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", rt),
        ];
        if let Some(value) = secret.as_deref() {
            fields.push(("client_secret", value));
        }
        let request = self
            .http
            .post(format!("{}/token", self.oauth))
            .form(&fields);
        // A chat timeout, a dropped socket or shutdown may cancel this
        // caller *after* Twitch consumed the single-use grant. Finish the
        // exchange and persist its result under the same lock in all cases.
        let api = self.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let mut token = token;
            let res = request.send().await?;
            if matches!(
                res.status(),
                StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            ) {
                let body = res.json::<Value>().await?;
                if let Some(issue) = ClientIssue::from_response(&body) {
                    return Err(issue.into());
                }
                let reason = body["message"].as_str().unwrap_or("");
                if reason.eq_ignore_ascii_case("invalid refresh token")
                    || body["error"] == "invalid_grant"
                {
                    return Ok(false);
                }
                // A gateway or configuration error does not revoke a grant.
                bail!(crate::i18n::text(
                    "Twitch не подтвердил обновление входа. Данные входа сохранены.",
                    "Twitch did not confirm the refresh. Your saved sign-in is intact."
                ));
            }
            api.store(&mut token, res.error_for_status()?.json().await?, true)?;
            Ok(true)
        })
        .await?
    }

    pub async fn login(
        &mut self,
        interactive: bool,
        code: impl FnOnce(&str, &str),
    ) -> Result<bool> {
        ensure!(
            !self.client_id.is_empty(),
            crate::i18n::text(
                "Укажите Client ID приложения Twitch",
                "Enter your Twitch app Client ID"
            )
        );
        if self.flush().await.is_err() {
            self.retry_save.notify_one();
        }
        if self.validate().await? || (self.refresh(None).await? && self.validate().await?) {
            return Ok(true);
        }
        if !interactive {
            return Ok(false);
        }
        let mut scopes = REWARD_SCOPE.to_owned();
        if self.request_chat {
            scopes.push_str(" user:read:chat user:write:chat");
        }
        for scope in &self.role_scopes {
            scopes.push(' ');
            scopes.push_str(scope);
        }
        let params = [
            ("client_id", self.client_id.as_str()),
            ("scopes", scopes.as_str()),
        ];
        let res = self
            .http
            .post(format!("{}/device", self.oauth))
            .form(&params)
            .send()
            .await?;
        let status = res.status();
        let d: Value = res.json().await?;
        ensure!(
            status.is_success(),
            "{}",
            d["message"].as_str().unwrap_or(crate::i18n::text(
                "Не удалось начать авторизацию",
                "Could not start sign-in"
            ))
        );
        let device = d["device_code"].as_str().context(crate::i18n::text(
            "Нет кода устройства Twitch",
            "Missing Twitch device code",
        ))?;
        let uri = d["verification_uri"]
            .as_str()
            .filter(|s| {
                s.starts_with("https://www.twitch.tv/") || s.starts_with("https://twitch.tv/")
            })
            .unwrap_or("https://www.twitch.tv/activate");
        code(
            d["user_code"].as_str().context(crate::i18n::text(
                "Нет кода входа Twitch",
                "Missing Twitch sign-in code",
            ))?,
            uri,
        );
        let mut interval = d["interval"].as_u64().unwrap_or(5).clamp(1, 60);
        let deadline = Instant::now()
            + Duration::from_secs(d["expires_in"].as_u64().unwrap_or(1800).min(3600));
        while Instant::now() < deadline {
            sleep(Duration::from_secs(interval)).await;
            let res = self
                .http
                .post(format!("{}/token", self.oauth))
                .form(&[
                    params[0],
                    params[1],
                    ("device_code", device),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ])
                .send()
                .await?;
            let status = res.status();
            let data: Value = res.json().await?;
            if status.is_success() {
                self.store(&mut *self.token.lock().await, data, false)?;
                ensure!(
                    self.validate().await?,
                    crate::i18n::text("Токен не прошёл проверку", "Token validation failed")
                );
                return Ok(true);
            }
            match data["message"].as_str().unwrap_or(crate::i18n::text(
                "Авторизация отклонена",
                "Authorization denied",
            )) {
                "authorization_pending" => {}
                "slow_down" => interval += 5,
                message => bail!("{message}"),
            }
        }
        bail!(crate::i18n::text(
            "Время ожидания кода истекло",
            "The sign-in code expired"
        ))
    }

    pub async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Value,
    ) -> Result<Value> {
        let mut refreshed = false;
        let mut limited = 0;
        loop {
            let token = self.token.lock().await.data["access_token"]
                .as_str()
                .context(crate::i18n::text(
                    "Требуется вход в Twitch",
                    "Sign in to Twitch",
                ))?
                .to_owned();
            let mut req = self
                .http
                .request(method.clone(), format!("{}{path}", self.helix))
                .header("Client-Id", &self.client_id)
                .bearer_auth(&token)
                .query(query);
            if !body.is_null() {
                req = req.json(&body);
            }
            let res = req.send().await.context(crate::i18n::text(
                "Нет связи с api.twitch.tv",
                "Cannot reach api.twitch.tv",
            ))?;
            let status = res.status();
            match status {
                StatusCode::UNAUTHORIZED => {
                    if self.identity(&token).await?.is_some() {
                        bail!(crate::i18n::text(
                            "Twitch отклонил запрос. Проверьте права приложения для этой функции.",
                            "Twitch declined the request. Check the app permissions for this feature."
                        ));
                    }
                    ensure!(
                        !refreshed && self.refresh(Some(&token)).await?,
                        crate::i18n::text("Требуется повторная авторизация", "Sign in again")
                    );
                    refreshed = true;
                }
                StatusCode::TOO_MANY_REQUESTS => {
                    limited += 1;
                    ensure!(
                        limited < 3,
                        crate::i18n::text("Превышен лимит запросов", "Too many requests")
                    );
                    sleep(Duration::from_millis(limited * 1500)).await;
                }
                StatusCode::NO_CONTENT => return Ok(Value::Null),
                StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST
                    if path == REDEMPTIONS
                        && query.iter().any(|(k, _)| *k == "id")
                        && (status == StatusCode::NOT_FOUND || method == Method::PATCH) =>
                {
                    // A previous PATCH may have succeeded despite a lost response.
                    return Ok(json!({"data":[]}));
                }
                StatusCode::FORBIDDEN if path == REWARDS && method == Method::POST => {
                    bail!(crate::i18n::text(
                        "Twitch не дал создать награду: нужен статус компаньона или партнёра",
                        "Twitch requires Affiliate or Partner status to create a reward"
                    ))
                }
                _ if status.is_success() => return Ok(res.json().await?),
                _ => {
                    let data = res.json::<Value>().await.unwrap_or_default();
                    let message = data["message"]
                        .as_str()
                        .unwrap_or(crate::i18n::text("Ошибка Twitch", "Twitch error"));
                    if status == StatusCode::FORBIDDEN
                        && message
                            .to_ascii_lowercase()
                            .contains("must have partner or affiliate status")
                    {
                        return Err(PointsUnavailable.into());
                    }
                    bail!("{status}: {message}");
                }
            }
        }
    }

    // A redemption-level 404 is ambiguous. Verify the complete, unfiltered
    // reward list for this broadcaster before concluding a reward is gone.
    pub async fn reward(&self, rid: &str) -> Result<Option<Value>> {
        let data = self
            .request(
                Method::GET,
                REWARDS,
                &[("broadcaster_id", &self.bid)],
                Value::Null,
            )
            .await?;
        let rows = data["data"].as_array().context(crate::i18n::text(
            "Нет списка наград Twitch",
            "Missing Twitch rewards list",
        ))?;
        ensure!(
            rows.iter().all(|r| {
                r["id"].as_str().is_some_and(|id| !id.is_empty())
                    && r.get("broadcaster_id").is_none_or(|bid| bid == &self.bid)
            }),
            crate::i18n::text(
                "Некорректный список наград Twitch",
                "Invalid Twitch rewards list"
            )
        );
        Ok(rows.iter().find(|r| r["id"] == rid).cloned())
    }

    pub async fn unfulfilled(&self, rid: &str) -> Result<Vec<Value>> {
        let mut orders = Vec::new();
        let mut cursor = String::new();
        loop {
            let mut query = vec![
                ("broadcaster_id", self.bid.as_str()),
                ("reward_id", rid),
                ("status", "UNFULFILLED"),
                ("first", "50"),
            ];
            if !cursor.is_empty() {
                query.push(("after", &cursor));
            }
            let data = self
                .request(Method::GET, REDEMPTIONS, &query, Value::Null)
                .await?;
            let rows = data["data"].as_array().context(crate::i18n::text(
                "Нет списка заказов Twitch",
                "Missing Twitch redemption list",
            ))?;
            orders.extend_from_slice(rows);
            let next = data["pagination"]["cursor"].as_str().unwrap_or("");
            if next.is_empty() || next == cursor || rows.is_empty() {
                return Ok(orders);
            }
            cursor = next.to_string();
        }
    }

    pub async fn redemptions(
        &self,
        rid: &str,
        ids: &[String],
        answer: Option<bool>,
    ) -> Result<Vec<Value>> {
        ensure!(
            (1..=50).contains(&ids.len()),
            crate::i18n::text(
                "Некорректный размер пакета заказов",
                "Invalid redemption batch size"
            )
        );
        let mut query = vec![("broadcaster_id", self.bid.as_str()), ("reward_id", rid)];
        query.extend(ids.iter().map(|id| ("id", id.as_str())));
        let (method, body) = match answer {
            Some(played) => (
                Method::PATCH,
                json!({"status": if played {"FULFILLED"} else {"CANCELED"}}),
            ),
            None => (Method::GET, Value::Null),
        };
        let mut data = self.request(method, REDEMPTIONS, &query, body).await?;
        Ok(std::mem::take(data["data"].as_array_mut().context(
            crate::i18n::text(
                "Нет ответа Twitch по заказам",
                "Twitch did not return redemption data",
            ),
        )?))
    }
}
