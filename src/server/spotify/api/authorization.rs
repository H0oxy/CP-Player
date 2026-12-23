//! A single account per installation. The vault contains only Client ID and
//! refresh token. Access tokens and in-progress PKCE attempts stay in memory.
use super::{CatalogError, failed, malformed, text, unavailable};
use crate::vault;
use parking_lot::Mutex;
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

mod login;

#[derive(Clone)]
pub struct Api(Arc<Inner>);

struct Inner {
    path: PathBuf,
    client: Result<Client, String>,
    state: Mutex<State>,
    renewing: tokio::sync::Mutex<()>,
    catalog: String,
    token_url: String,
}

#[derive(Default)]
struct State {
    generation: u64,
    client_id: String,
    refresh: String,
    active: Option<(String, Instant)>,
    dirty: bool,
    pending: Option<login::Pending>,
    error: String,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
}

fn storage_error() -> String {
    text(
        "Не удалось открыть хранилище учётных данных Windows для Spotify.",
        "Could not access Windows Credential Manager for Spotify.",
    )
    .into()
}

fn sign_in() -> String {
    text("Войдите в Spotify заново.", "Sign in to Spotify again.").into()
}

impl State {
    fn persist(&mut self, path: &Path) -> Result<(), String> {
        if self.dirty {
            let saved = json!({"client_id":self.client_id, "refresh_token":self.refresh});
            vault::write(path, &saved).map_err(|_| storage_error())?;
            self.dirty = false;
            self.error.clear();
        }
        Ok(())
    }

    fn set_tokens(&mut self, tokens: Tokens, path: &Path) {
        let until = Instant::now() + Duration::from_secs(tokens.expires_in.min(86400));
        self.active = Some((tokens.access_token, until));
        if let Some(token) = tokens.refresh_token.filter(|s| !s.is_empty()) {
            self.refresh = token;
            self.dirty = true;
        }
        self.error = self.persist(path).err().unwrap_or_default();
    }

    fn current(&self, generation: u64, rejected: Option<&str>) -> Result<Option<String>, String> {
        if self.generation != generation || self.refresh.is_empty() {
            return Err(sign_in());
        }
        Ok(self
            .active
            .as_ref()
            .filter(|(access, until)| {
                Some(access.as_str()) != rejected
                    && *until > Instant::now() + Duration::from_secs(30)
            })
            .map(|(access, _)| access.clone()))
    }
}

impl Api {
    pub fn new(dir: &Path) -> Self {
        let path = dir.join("spotify-account");
        let mut state = State::default();
        match vault::read(&path) {
            Ok(Some(value)) => {
                if let (Some(id), Some(refresh)) =
                    (value["client_id"].as_str(), value["refresh_token"].as_str())
                {
                    state.client_id = id.to_owned();
                    state.refresh = refresh.to_owned();
                } else {
                    state.error = storage_error();
                }
            }
            Err(_) => state.error = storage_error(),
            Ok(None) => {}
        }
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| unavailable());
        Self(Arc::new(Inner {
            path,
            client,
            state: Mutex::new(state),
            renewing: Default::default(),
            catalog: "https://api.spotify.com/v1".into(),
            token_url: "https://accounts.spotify.com/api/token".into(),
        }))
    }

    #[cfg(test)]
    pub(super) fn for_test(dir: &Path, root: &str) -> Self {
        let mut api = Self::new(dir);
        let inner = Arc::get_mut(&mut api.0).unwrap();
        inner.catalog = format!("{root}/v1");
        inner.token_url = format!("{root}/api/token");
        inner.client = Ok(Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap());
        api
    }

    pub fn status(&self) -> Value {
        let mut state = self.0.state.lock();
        let _ = state.persist(&self.0.path);
        json!({
            "connected": !state.refresh.is_empty(),
            "client_id":state.client_id,
            "redirect_uri": login::REDIRECT,
            "pending":state.pending.is_some(),
            "error":state.error,
        })
    }

    pub fn logout(&self) -> Result<(), String> {
        let mut state = self.0.state.lock();
        vault::delete(&self.0.path).map_err(|_| storage_error())?;
        *state = State {
            generation: state.generation + 1,
            ..Default::default()
        };
        Ok(())
    }

    pub(super) fn session(&self) -> u64 {
        self.0.state.lock().generation
    }

    fn client(&self) -> Result<&Client, String> {
        self.0.client.as_ref().map_err(Clone::clone)
    }

    // Only a confirmed invalid grant invalidates the stored login. Never surface
    // the token endpoint's response body or reqwest URLs in the UI or logs.
    async fn exchange(
        &self,
        fields: &[(&str, &str)],
        refreshing: Option<u64>,
    ) -> Result<Tokens, String> {
        let response = self
            .client()?
            .post(&self.0.token_url)
            .form(fields)
            .send()
            .await
            .map_err(|_| unavailable())?;
        if !response.status().is_success() {
            if !matches!(
                response.status(),
                StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED
            ) {
                return Err(failed(&response));
            }
            let error = response.json::<Value>().await.unwrap_or_default();
            if error["error"] == "invalid_grant" {
                if let Some(generation) = refreshing {
                    self.expire(generation, None);
                }
                return Err(sign_in());
            }
            return Err(text(
                "Spotify не подтвердил вход. Проверьте Client ID и Redirect URI.",
                "Spotify could not confirm sign-in. Check the Client ID and Redirect URI.",
            )
            .into());
        }
        let data = response.json::<Tokens>().await.map_err(|_| malformed())?;
        if data.access_token.is_empty()
            || data.expires_in == 0
            || (refreshing.is_none() && data.refresh_token.as_deref().is_none_or(str::is_empty))
        {
            return Err(malformed());
        }
        Ok(data)
    }

    fn expire(&self, generation: u64, rejected: Option<&str>) {
        let mut state = self.0.state.lock();
        if state.generation != generation
            || rejected.is_some_and(|access| {
                state
                    .active
                    .as_ref()
                    .is_none_or(|(token, _)| token != access)
            })
        {
            return;
        }
        state.generation += 1;
        state.active = None;
        state.refresh.clear();
        state.dirty = false;
        state.error = if vault::delete(&self.0.path).is_ok() {
            sign_in()
        } else {
            storage_error()
        };
    }

    async fn token(&self, generation: u64, rejected: Option<String>) -> Result<String, String> {
        {
            let mut state = self.0.state.lock();
            let _ = state.persist(&self.0.path);
            if let Some(ready) = state.current(generation, rejected.as_deref())? {
                return Ok(ready);
            }
        }
        // A cancelled search must not lose the replacement refresh token. Waiters
        // recheck the token after taking the lock to share one refresh.
        let api = self.clone();
        tokio::spawn(async move {
            let _guard = api.0.renewing.lock().await;
            let (id, refresh) = {
                let state = api.0.state.lock();
                if let Some(ready) = state.current(generation, rejected.as_deref())? {
                    return Ok(ready);
                }
                (state.client_id.clone(), state.refresh.clone())
            };
            let tokens = api
                .exchange(
                    &[
                        ("client_id", &id),
                        ("grant_type", "refresh_token"),
                        ("refresh_token", &refresh),
                    ],
                    Some(generation),
                )
                .await?;
            let mut state = api.0.state.lock();
            if state.generation != generation {
                return Err(sign_in());
            }
            let access = tokens.access_token.clone();
            state.set_tokens(tokens, &api.0.path);
            Ok(access)
        })
        .await
        .map_err(|_| unavailable())?
    }

    pub(super) async fn get(
        &self,
        generation: u64,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Value, CatalogError> {
        let mut access = self.token(generation, None).await?;
        for retry in [false, true] {
            let response = self
                .client()?
                .get(format!("{}/{path}", self.0.catalog))
                .query(query)
                .bearer_auth(&access)
                .send()
                .await
                .map_err(|_| unavailable())?;
            if response.status() == StatusCode::UNAUTHORIZED {
                if retry {
                    self.expire(generation, Some(&access));
                    return Err(sign_in().into());
                }
                access = self.token(generation, Some(access)).await?;
                continue;
            }
            if !response.status().is_success() {
                return Err(CatalogError::from_response(response).await);
            }
            let data = response.json::<Value>().await.map_err(|_| malformed())?;
            return if self.session() == generation {
                Ok(data)
            } else {
                Err(sign_in().into())
            };
        }
        Err(sign_in().into())
    }
}
