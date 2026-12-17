use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};

const SCOPES: [&str; 2] = ["channel:manage:redemptions", "channel:read:redemptions"];
pub(super) const REWARDS: &str = "/channel_points/custom_rewards";
const REDEMPTIONS: &str = "/channel_points/custom_rewards/redemptions";

pub(super) struct Api {
    http: Client,
    oauth: String,
    helix: String,
    client_id: String,
    path: PathBuf,
    token: Mutex<Value>,
    pub bid: String,
    pub login: String,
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
        let token = crate::store::read_json(&path, Value::Null);
        Ok(Self {
            http: Client::builder().timeout(Duration::from_secs(20)).build()?,
            oauth: "https://id.twitch.tv/oauth2".into(),
            helix: "https://api.twitch.tv/helix".into(),
            client_id,
            path,
            token: Mutex::new(token),
            bid: String::new(),
            login: String::new(),
        })
    }

    fn store(&self, token: &mut Value, data: Value) -> Result<()> {
        let access = data["access_token"].as_str().context("Нет токена Twitch")?;
        *token = json!({
            "access_token": access,
            "refresh_token": data["refresh_token"].as_str().or_else(|| token["refresh_token"].as_str()).unwrap_or(""),
            "obtained_at": SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs()
        });
        crate::store::write_json(&self.path, token)?;
        Ok(())
    }

    async fn identity(&self, access: &str) -> Result<Option<(String, String)>> {
        if access.is_empty() {
            return Ok(None);
        }
        let res = self
            .http
            .get(format!("{}/validate", self.oauth))
            .header("Authorization", format!("OAuth {access}"))
            .send()
            .await
            .context("Нет связи с id.twitch.tv")?;
        if res.status() == StatusCode::UNAUTHORIZED {
            return Ok(None);
        }
        let d: Value = res.error_for_status()?.json().await?;
        if d["client_id"] != self.client_id
            || !d["scopes"]
                .as_array()
                .is_some_and(|s| SCOPES.iter().all(|scope| s.iter().any(|v| v == scope)))
        {
            return Ok(None);
        }
        let bid = d["user_id"].as_str().unwrap_or("");
        let login = d["login"].as_str().unwrap_or("");
        Ok((!bid.is_empty() && !login.is_empty()).then(|| (bid.into(), login.into())))
    }

    async fn validate(&mut self) -> Result<bool> {
        let access = self.token.get_mut()["access_token"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        if let Some((bid, login)) = self.identity(&access).await? {
            self.bid = bid;
            self.login = login;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) async fn revalidate(&self) -> Result<bool> {
        let mut access = self.token.lock().await["access_token"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        for attempt in 0..2 {
            if let Some((bid, _)) = self.identity(&access).await? {
                return Ok(bid == self.bid);
            }
            if attempt != 0 || !self.refresh(Some(&access)).await? {
                break;
            }
            access = self.token.lock().await["access_token"]
                .as_str()
                .unwrap_or("")
                .to_owned();
        }
        Ok(false)
    }

    // Twitch may rotate the refresh token. Concurrent 401s must share the result.
    async fn refresh(&self, failed: Option<&str>) -> Result<bool> {
        let mut token = self.token.lock().await;
        if failed.is_some_and(|old| token["access_token"] != old) {
            return Ok(true);
        }
        let Some(rt) = token["refresh_token"].as_str().filter(|v| !v.is_empty()) else {
            return Ok(false);
        };
        let res = self
            .http
            .post(format!("{}/token", self.oauth))
            .form(&[
                ("client_id", self.client_id.as_str()),
                ("grant_type", "refresh_token"),
                ("refresh_token", rt),
            ])
            .send()
            .await?;
        if matches!(
            res.status(),
            StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED
        ) {
            return Ok(false);
        }
        self.store(&mut token, res.error_for_status()?.json().await?)?;
        Ok(true)
    }

    pub async fn login(
        &mut self,
        interactive: bool,
        code: impl FnOnce(&str, &str),
    ) -> Result<bool> {
        ensure!(
            !self.client_id.is_empty(),
            "Укажите Client ID приложения Twitch"
        );
        if self.validate().await? || (self.refresh(None).await? && self.validate().await?) {
            return Ok(true);
        }
        if !interactive {
            return Ok(false);
        }
        let scopes = SCOPES.join(" ");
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
            d["message"]
                .as_str()
                .unwrap_or("Не удалось начать авторизацию")
        );
        let device = d["device_code"]
            .as_str()
            .context("Нет кода устройства Twitch")?;
        let uri = d["verification_uri"]
            .as_str()
            .filter(|s| {
                s.starts_with("https://www.twitch.tv/") || s.starts_with("https://twitch.tv/")
            })
            .unwrap_or("https://www.twitch.tv/activate");
        code(
            d["user_code"].as_str().context("Нет кода входа Twitch")?,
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
                self.store(&mut *self.token.lock().await, data)?;
                ensure!(self.validate().await?, "Токен не прошёл проверку");
                return Ok(true);
            }
            match data["message"].as_str().unwrap_or("Авторизация отклонена") {
                "authorization_pending" => {}
                "slow_down" => interval += 5,
                message => bail!("{message}"),
            }
        }
        bail!("Время ожидания кода истекло")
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
            let token = self.token.lock().await["access_token"]
                .as_str()
                .context("Требуется вход в Twitch")?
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
            let res = req.send().await.context("Нет связи с api.twitch.tv")?;
            let status = res.status();
            match status {
                StatusCode::UNAUTHORIZED => {
                    ensure!(
                        !refreshed && self.refresh(Some(&token)).await?,
                        "Требуется повторная авторизация"
                    );
                    refreshed = true;
                }
                StatusCode::TOO_MANY_REQUESTS => {
                    limited += 1;
                    ensure!(limited < 3, "Превышен лимит запросов");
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
                    bail!("Twitch не дал создать награду: нужен статус компаньона или партнёра")
                }
                _ if status.is_success() => return Ok(res.json().await?),
                _ => {
                    let data = res.json::<Value>().await.unwrap_or_default();
                    bail!(
                        "{status}: {}",
                        data["message"].as_str().unwrap_or("Ошибка Twitch")
                    );
                }
            }
        }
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
            let rows = data["data"]
                .as_array()
                .context("Нет списка заказов Twitch")?;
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
            "Некорректный размер пакета заказов"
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
        Ok(std::mem::take(
            data["data"]
                .as_array_mut()
                .context("Нет ответа Twitch по заказам")?,
        ))
    }
}
