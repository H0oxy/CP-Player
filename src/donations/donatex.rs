//! Public-client authorization for DonateX. Only a short-lived code crosses the browser.
#[cfg(test)]
mod tests;

use super::{Hub, Link, credentials};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use parking_lot::Mutex;
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TOKEN_URL: &str = "https://donatex.gg/api/connect/token";
const SCOPE: &str = "openid offline_access donations.subscribe";

struct Login {
    state: String,
    client_id: String,
    verifier: String,
    redirect: String,
    started: Instant,
}

#[derive(Clone, Serialize, Deserialize)]
struct Grant {
    client_id: String,
    access_token: String,
    refresh_token: String,
    expires_at: u64,
}

#[derive(Default)]
pub(super) struct Session {
    login: Option<Login>,
    generation: u64,
    grant: Option<Grant>,
}

pub(super) fn redirect(port: u64) -> String {
    format!("http://127.0.0.1:{port}/donations/donatex")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Session {
    pub fn restore(&mut self, data: Value) -> Result<String> {
        let grant: Grant = serde_json::from_value(data)?;
        let key = grant.access_token.clone();
        self.grant = Some(grant);
        Ok(key)
    }

    pub fn reset(&mut self) {
        self.generation += 1;
        self.login = None;
        self.grant = None;
    }

    fn authorize(&mut self, id: &str, port: u64) -> Result<url::Url> {
        ensure!(
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(&c)),
            crate::i18n::text(
                "Введите Client ID публичного приложения DonateX",
                "Enter the Client ID of your public DonateX app"
            )
        );
        let login = Login {
            client_id: id.to_owned(),
            redirect: redirect(port),
            state: URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>()),
            verifier: URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>()),
            started: Instant::now(),
        };
        let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, login.verifier.as_bytes()));
        let mut url = url::Url::parse("https://donatex.gg/api/connect/authorize")?;
        url.query_pairs_mut()
            .append_pair("client_id", id)
            .append_pair("redirect_uri", &login.redirect)
            .append_pair("response_type", "code")
            .append_pair("scope", SCOPE)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &login.state);
        self.generation += 1;
        self.login = Some(login);
        Ok(url)
    }

    fn take_login(&mut self, state: &Value) -> Result<(u64, Login)> {
        ensure!(
            self.login.as_ref().is_some_and(
                |l| l.started.elapsed() < Duration::from_secs(600) && state == &l.state
            ),
            crate::i18n::text(
                "Ссылка устарела. Начните вход в DonateX заново из плеера",
                "This link has expired. Restart DonateX sign-in from the player"
            )
        );
        Ok((self.generation, self.login.take().unwrap()))
    }

    fn save(&mut self, link: &Link, generation: u64, grant: Grant) -> Result<()> {
        ensure!(
            self.generation == generation,
            crate::i18n::text(
                "Подключение DonateX изменилось. Повторите вход",
                "The DonateX connection has changed. Sign in again"
            )
        );
        credentials::write(&link.path, &json!(grant)).map_err(|e| {
            anyhow::anyhow!(crate::tr!(
                "Не удалось сохранить доступ DonateX в Windows. {e}",
                "Could not save your DonateX credentials in Windows. {e}"
            ))
        })?;
        *link.status.lock() = "waiting";
        link.key.send_replace(Some(grant.access_token.clone()));
        self.grant = Some(grant);
        Ok(())
    }
}

async fn exchange(url: &str, id: &str, fields: &[(&str, &str)]) -> Result<Grant> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()?;
    let mut params = fields.to_vec();
    params.push(("client_id", id));
    let response = client
        .post(url)
        .form(&params)
        .send()
        .await
        .context(crate::i18n::text(
            "Не удалось связаться с DonateX",
            "Could not reach DonateX",
        ))?;
    ensure!(
        response.status().is_success(),
        crate::i18n::text(
            "DonateX отклонил запрос. Проверьте тип «Публичное (PKCE)», Client ID и адрес возврата",
            "DonateX rejected the request. Check the Public (PKCE) app type, Client ID and redirect URI"
        )
    );
    let payload: Value = response.json().await.context(crate::i18n::text(
        "Неверный ответ DonateX",
        "Invalid response from DonateX",
    ))?;
    if let Some(scope) = payload["scope"].as_str() {
        ensure!(
            scope.split_whitespace().any(|s| s == "donations.subscribe"),
            crate::i18n::text(
                "Разрешите «Оповещения и вебхуки» в DonateX",
                "Allow notifications and webhooks in DonateX"
            )
        );
    }
    let read = |field: &str| {
        payload[field]
            .as_str()
            .filter(|s| !s.is_empty() && s.bytes().all(|v| v.is_ascii_graphic()))
            .map(str::to_owned)
    };
    let lifetime = payload["expires_in"].as_u64().unwrap_or(3600);
    ensure!(
        lifetime > 60,
        crate::i18n::text(
            "DonateX вернул истекающий ключ. Повторите вход",
            "The DonateX token is about to expire. Sign in again"
        )
    );
    Ok(Grant {
        access_token: read("access_token").context(crate::i18n::text(
            "DonateX не предоставил доступ",
            "DonateX did not grant access",
        ))?,
        refresh_token: read("refresh_token").context(crate::i18n::text(
            "DonateX не предоставил ключ обновления. Подтвердите доступ заново",
            "DonateX did not return a refresh token. Authorize the app again",
        ))?,
        expires_at: now().saturating_add(lifetime),
        client_id: id.to_owned(),
    })
}

impl Hub {
    pub(super) fn authorize_donatex(&self, id: &str) -> Result<Value> {
        let port = self.inner.lock().s["port"].as_u64().unwrap_or(8735);
        let url = self.dx.lock().authorize(id.trim(), port)?;
        crate::open_url(url.as_str());
        Ok(json!({}))
    }

    pub async fn complete_donatex(&self, d: &Value) -> Result<Value> {
        complete(&self.dx, &self.links["donatex"], d, TOKEN_URL).await
    }
}

async fn complete(session: &Mutex<Session>, link: &Link, d: &Value, url: &str) -> Result<Value> {
    let code = d["code"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096)
        .context(crate::i18n::text(
            "Вход в DonateX отменён",
            "DonateX sign-in canceled",
        ))?;
    let (generation, login) = session.lock().take_login(&d["state"])?;
    let grant = exchange(
        url,
        &login.client_id,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &login.redirect),
            ("code_verifier", &login.verifier),
        ],
    )
    .await?;
    session.lock().save(link, generation, grant)?;
    Ok(json!({}))
}

// SignalR authenticates on connection. Keep a working subscription open and
// rotate both credentials before reconnecting with an expiring access token.
pub(super) async fn renew(session: &Mutex<Session>, link: &Link, token: &str) -> Result<bool> {
    rotate(session, link, token, TOKEN_URL).await
}
async fn rotate(session: &Mutex<Session>, link: &Link, token: &str, url: &str) -> Result<bool> {
    let (generation, old) = {
        let session = session.lock();
        let Some(old) = &session.grant else {
            return Ok(false);
        };
        if old.access_token != token || old.expires_at > now() + 60 {
            return Ok(false);
        }
        (session.generation, old.clone())
    };
    let grant = exchange(
        url,
        &old.client_id,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &old.refresh_token),
        ],
    )
    .await?;
    let mut session = session.lock();
    if session
        .grant
        .as_ref()
        .is_some_and(|g| g.refresh_token == old.refresh_token)
    {
        session.save(link, generation, grant)?;
    }
    Ok(true)
}
