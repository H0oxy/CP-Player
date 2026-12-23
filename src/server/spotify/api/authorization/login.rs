//! Desktop OAuth authorization code with PKCE and a temporary loopback callback.
use super::{Api, Tokens, text, unavailable};
use axum::{
    Router,
    extract::{Query, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::digest::{SHA256, digest};
use serde::Deserialize;
use std::time::Duration;
use tokio::{net::TcpListener, sync::oneshot};
use url::Url;

pub(super) const REDIRECT: &str = "http://127.0.0.1:48937/callback";

pub(super) struct Pending {
    nonce: String,
    verifier: Option<String>,
    // Dropping the attempt on logout or completion releases the listener.
    _cancel: oneshot::Sender<()>,
}

#[derive(Clone)]
struct Callback {
    api: Api,
    authority: String,
}

#[derive(Deserialize)]
struct Reply {
    state: String,
    code: Option<String>,
    error: Option<String>,
}

fn invalid() -> String {
    text(
        "Ссылка входа Spotify недействительна. Вернитесь в Luma.",
        "Invalid Spotify sign-in link. Return to Luma.",
    )
    .into()
}

impl Api {
    pub async fn login(&self, client_id: &str) -> Result<String, String> {
        let client_id = client_id.trim();
        if client_id.len() != 32 || !client_id.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(text(
                "Введите Client ID приложения Spotify из 32 символов.",
                "Enter the 32-character Spotify app Client ID.",
            )
            .into());
        }
        let generation = {
            let state = self.0.state.lock();
            if state.pending.is_some() || !state.refresh.is_empty() {
                return Err(text(
                    "Вход в Spotify уже выполнен или ожидает подтверждения.",
                    "Spotify is already connected or awaiting authorization.",
                )
                .into());
            }
            state.generation
        };
        self.client()?;
        #[cfg(not(test))]
        let port = 48937;
        #[cfg(test)]
        let port = 0;
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await.map_err(|_| {
            text("Не удалось открыть порт 48937 для входа в Spotify. Проверьте другие окна Luma.", "Could not open port 48937 for Spotify sign-in. Check other Luma instances.")
        })?;
        let authority = listener
            .local_addr()
            .map_err(|_| unavailable())?
            .to_string();
        let redirect = format!("http://{authority}/callback");
        let verifier = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
        let nonce = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
        let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()));
        let mut authorize =
            Url::parse("https://accounts.spotify.com/authorize").map_err(|_| unavailable())?;
        authorize.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", &redirect),
            ("scope", "playlist-read-private"),
            ("state", &nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        let (cancel, stopped) = oneshot::channel();
        {
            let mut state = self.0.state.lock();
            if generation != state.generation || state.pending.is_some() {
                return Err(invalid());
            }
            state.error.clear();
            state.client_id = client_id.to_owned();
            state.pending = Some(Pending {
                nonce: nonce.clone(),
                verifier: Some(verifier),
                _cancel: cancel,
            });
        }
        let api = self.clone();
        let router = Router::new()
            .route("/callback", get(callback))
            .with_state(Callback {
                api: api.clone(),
                authority,
            });
        tokio::spawn(async move {
            let timeout_api = api.clone();
            let timeout_nonce = nonce.clone();
            let result = axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    if tokio::time::timeout(Duration::from_secs(180), stopped)
                        .await
                        .is_err()
                    {
                        let _ = timeout_api.finish(
                            &timeout_nonce,
                            Err(text(
                                "Время входа в Spotify истекло. Повторите вход.",
                                "Spotify sign-in timed out. Try again.",
                            )
                            .into()),
                        );
                    }
                })
                .await;
            if result.is_err() {
                let _ = api.finish(&nonce, Err(unavailable()));
            }
        });
        Ok(authorize.into())
    }

    fn finish(&self, nonce: &str, result: Result<Tokens, String>) -> Result<(), String> {
        let mut state = self.0.state.lock();
        if state.pending.as_ref().is_none_or(|p| p.nonce != nonce) {
            return Err(invalid());
        }
        state.pending = None;
        match result {
            Ok(tokens) => {
                state.generation += 1;
                state.set_tokens(tokens, &self.0.path);
                if state.dirty {
                    return Err(state.error.clone());
                }
                Ok(())
            }
            Err(error) => {
                state.error = error.clone();
                Err(error)
            }
        }
    }

    async fn confirm(&self, reply: Reply, redirect: &str) -> Result<(), String> {
        let (id, verifier) = {
            let mut state = self.0.state.lock();
            let verifier = state
                .pending
                .as_mut()
                .filter(|p| p.nonce == reply.state)
                .and_then(|p| p.verifier.take())
                .ok_or_else(invalid)?;
            (state.client_id.clone(), verifier)
        };
        let result = match reply.code {
            Some(code) if reply.error.is_none() && !code.is_empty() => {
                self.exchange(
                    &[
                        ("client_id", &id),
                        ("grant_type", "authorization_code"),
                        ("code", &code),
                        ("redirect_uri", redirect),
                        ("code_verifier", &verifier),
                    ],
                    None,
                )
                .await
            }
            _ => Err(text("Вход в Spotify отменён.", "Spotify sign-in cancelled.").into()),
        };
        self.finish(&reply.state, result)
    }
}

async fn callback(
    State(Callback { api, authority }): State<Callback>,
    method: Method,
    headers: HeaderMap,
    Query(reply): Query<Reply>,
) -> Response {
    if method != Method::GET
        || headers.get("host").and_then(|h| h.to_str().ok()) != Some(&authority)
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let result = tokio::spawn(async move {
        api.confirm(reply, &format!("http://{authority}/callback"))
            .await
    })
    .await
    .unwrap_or_else(|_| Err(unavailable()));
    let (status, message) = match result {
        Ok(()) => (
            StatusCode::OK,
            text(
                "Spotify подключён. Закройте вкладку и вернитесь в Luma.",
                "Spotify connected. Close this tab and return to Luma.",
            )
            .to_owned(),
        ),
        Err(error) => (StatusCode::BAD_REQUEST, error),
    };
    (
        status,
        [
            ("cache-control", "no-store"),
            ("referrer-policy", "no-referrer"),
            ("content-security-policy", "default-src 'none'"),
        ],
        message,
    )
        .into_response()
}
