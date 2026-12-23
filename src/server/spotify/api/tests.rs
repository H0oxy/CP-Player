use super::*;
use crate::vault;
use axum::{
    Form, Json, Router,
    extract::Query,
    http::HeaderMap,
    routing::{get, post},
};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use url::Url;

const ID: &str = "0123456789abcdef0123456789abcdef";
const SONG: &str = "1234567890123456789012";
type Fields = HashMap<String, String>;

async fn fixture(router: Router) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    (dir, root)
}

fn track() -> Value {
    json!({"id":SONG, "artists":[{"name":"А"},{"name":"B"}], "type":"track", "duration_ms":100100, "name":"Song"})
}

fn tokens(inner: Value) -> Json<Value> {
    let mut value = json!({"access_token":"fake-access","expires_in":3600});
    if !inner.is_null() {
        value["refresh_token"] = inner;
    }
    Json(value)
}

fn saved(dir: &tempfile::TempDir) -> Value {
    vault::read(&dir.path().join("spotify-account"))
        .unwrap()
        .unwrap_or_default()
}

fn connected(dir: &tempfile::TempDir, root: &str) -> Api {
    vault::write(
        &dir.path().join("spotify-account"),
        &json!({"client_id":ID,"refresh_token":"fake-refresh"}),
    )
    .unwrap();
    Api::for_test(dir.path(), root)
}

#[tokio::test]
async fn restricted_catalog_uses_one_public_card_and_preserves_the_login() {
    use crate::server::spotify::metadata;
    let (dir, root) = fixture(
        Router::new()
            .route("/api/token", post(|| async { tokens(Value::Null) }))
            .route("/v1/playlists/{id}", get(|| async {
                Json(json!({"name":"Radio","items":{"total":3}}))
            }))
            .route("/v1/playlists/{id}/items", get(|| async { StatusCode::FORBIDDEN }))
            .route("/v1/tracks/{id}", get(|| async { StatusCode::NOT_FOUND }))
            .route("/v1/albums/{id}", get(|| async { StatusCode::TOO_MANY_REQUESTS }))
            .route("/v1/search", get(|| async {
                (StatusCode::FORBIDDEN, "Active Premium subscription required for the owner of the app. private-diagnostic")
            })),
    ).await;
    let api = connected(&dir, &root);
    for kind in ["playlist", "track"] {
        let (list, public) = metadata(&api, kind, SONG, async {
            Ok(Playlist {
                title: "Visible".into(),
                songs: vec![song(&track()).unwrap()],
                skipped: 0,
            })
        })
        .await
        .unwrap();
        assert!(public);
        assert_eq!(list.title, "Visible");
        assert_eq!(list.songs[0].id, SONG);
    }
    let error = metadata(&api, "playlist", SONG, async {
        Err("no public card".into())
    })
    .await
    .unwrap_err();
    assert!(!error.contains("no public card"));
    let error = metadata(&api, "album", SONG, async {
        panic!("do not retry a rate limit")
    })
    .await
    .unwrap_err();
    assert!(error.to_lowercase().contains("spotify"));
    let denial = api.search("example").await.unwrap_err();
    assert!(denial.restricted);
    assert!(denial.reason.contains("Premium"));
    assert!(!denial.reason.contains("private-diagnostic"));
    assert_eq!(saved(&dir)["refresh_token"], "fake-refresh");
}

#[tokio::test]
async fn pkce_nonce_challenge_consent_restart_and_logout() {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use ring::digest::{SHA256, digest};
    let (dir, root) = fixture(Router::new().route(
        "/api/token",
        post(|Form(fields): Form<Fields>| async move {
            assert_eq!(fields["client_id"], ID);
            assert!(!fields.contains_key("client_secret"));
            assert_eq!(fields["grant_type"], "authorization_code");
            let verifier = fields["code_verifier"].as_bytes();
            assert_eq!(verifier.len(), 43);
            assert_eq!(
                URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier)),
                fields["code"]
            );
            assert!(fields["redirect_uri"].starts_with("http://127.0.0.1:"));
            tokens(json!("replacement"))
        }),
    ))
    .await;
    let api = Api::for_test(dir.path(), &root);
    assert!(api.login("bad domain").await.is_err());
    let auth = Url::parse(&api.login(ID).await.unwrap()).unwrap();
    assert_eq!(auth.host_str(), Some("accounts.spotify.com"));
    let fields = auth.query_pairs().into_owned().collect::<Fields>();
    assert_eq!(fields["scope"], "playlist-read-private");
    assert_eq!(fields["code_challenge_method"], "S256");
    assert!(!fields.contains_key("code_verifier"));
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let callback = |state: &str| {
        client.get(&fields["redirect_uri"]).query(&[
            ("state", state),
            ("code", fields["code_challenge"].as_str()),
        ])
    };
    assert_eq!(
        callback("wrong").send().await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(api.status()["pending"], true);
    assert!(saved(&dir).is_null());
    let result = callback(&fields["state"]).send().await.unwrap();
    assert_eq!(result.status(), StatusCode::OK);
    assert_eq!(result.headers()["cache-control"], "no-store");
    assert_eq!(
        saved(&dir),
        json!({"client_id":ID,"refresh_token":"replacement"})
    );
    assert!(!api.status().to_string().contains("replacement"));
    let restarted = Api::for_test(dir.path(), &root);
    assert_eq!(restarted.status()["connected"], true);
    restarted.logout().unwrap();
    assert!(saved(&dir).is_null());
    assert_eq!(restarted.status()["connected"], false);
}

#[tokio::test]
async fn search_and_import_share_a_refresh_and_preserve_order_and_skips() {
    let refreshes = Arc::new(AtomicUsize::new(0));
    let calls = refreshes.clone();
    let app = Router::new()
        .route("/api/token",post(move |Form(fields):Form<Fields>| async move {
            calls.fetch_add(1,Ordering::Relaxed);
            assert_eq!(fields["grant_type"],"refresh_token");
            assert_eq!(fields["refresh_token"],"fake-refresh");
            tokens(Value::Null)
        }))
        .route("/v1/search",get(|Query(fields):Query<Fields>, headers: HeaderMap|async move {
            assert_eq!(headers["authorization"],"Bearer fake-access");
            assert_eq!(fields["q"],"Трек & song");
            assert_eq!(fields["limit"],"10");
            Json(json!({"tracks":{"items":[null,track()]}}))
        }))
        .route("/v1/tracks/{id}",get(||async { Json(track()) }))
        .route("/v1/playlists/{id}",get(||async {
            Json(json!({"name":"One","items":{"items":[{"item":track()}, {"is_local":true,"item":track()}],
                "offset":0,"total":5,"next":"http://never-follow.invalid/"}}))
        }))
        .route("/v1/playlists/{id}/items",get(|Query(fields): Query<Fields>|async move {
            assert_eq!(fields["offset"],"2");
            let mut last = track();
            last["name"]=json!("Last");
            Json(json!({"offset":2,"total":5,"items":[{"item":null},{"item":{"type":"episode"}},{"track":last}]}))
        }))
        .route("/v1/albums/{id}",get(||async {
            Json(json!({"name":"Album","tracks":{"items":[track()], "offset":0,"total":1}}))
        }));
    let (dir, root) = fixture(app).await;
    let api = connected(&dir, &root);
    let (songs, list, album, single) = tokio::join!(
        api.search("Трек & song"),
        api.playlist(SONG),
        api.album(SONG),
        api.track(SONG)
    );
    assert_eq!(songs.unwrap()[0].artists, ["А", "B"]);
    assert_eq!(single.unwrap().seconds, 100.1);
    let list = list.unwrap();
    assert_eq!(list.songs.len(), 2);
    assert_eq!(list.songs[1].title, "Last");
    assert_eq!(list.skipped, 3);
    assert_eq!(album.unwrap().songs[0].id, SONG);
    assert_eq!(refreshes.load(Ordering::Relaxed), 1);
    assert_eq!(saved(&dir)["refresh_token"], "fake-refresh");
    assert!(api.track("../tracks").await.is_err());
}

#[tokio::test]
async fn only_invalid_grant_removes_a_saved_session() {
    let counter = Arc::new(AtomicUsize::new(0));
    let (dir, root) = fixture(Router::new().route(
        "/api/token",
        post(move || async move {
            let response = if counter.fetch_add(1, Ordering::Relaxed) == 0 {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::BAD_REQUEST
            };
            (
                response,
                Json(json!({"error":"invalid_grant","error_description":"do not display"})),
            )
        }),
    ))
    .await;
    let api = connected(&dir, &root);
    assert!(
        !api.search("test")
            .await
            .unwrap_err()
            .reason
            .contains("do not display")
    );
    assert_eq!(saved(&dir)["refresh_token"], "fake-refresh");
    assert!(api.search("test").await.is_err());
    assert!(saved(&dir).is_null());
    assert_eq!(api.status()["connected"], false);
}

#[tokio::test]
async fn refresh_rotation_survives_caller_cancellation_and_does_not_restore_logout() {
    let ready = Arc::new(tokio::sync::Notify::new());
    let proceed = Arc::new(tokio::sync::Notify::new());
    let signal = ready.clone();
    let resume = proceed.clone();
    let (dir, root) = fixture(
        Router::new()
            .route(
                "/api/token",
                post(move || async move {
                    signal.notify_one();
                    resume.notified().await;
                    tokens(json!("rotated"))
                }),
            )
            .route("/v1/tracks/{id}", get(|| async { Json(track()) })),
    )
    .await;
    for logout in [false, true] {
        let api = connected(&dir, &root);
        let caller = api.clone();
        let task = tokio::spawn(async move { caller.track(SONG).await });
        tokio::time::timeout(std::time::Duration::from_secs(5), ready.notified())
            .await
            .unwrap();
        if logout {
            api.logout().unwrap();
        } else {
            task.abort();
        }
        proceed.notify_one();
        if logout {
            assert!(task.await.unwrap().is_err());
            assert!(saved(&dir).is_null());
        } else {
            api.track(SONG).await.unwrap();
            assert_eq!(saved(&dir)["refresh_token"], "rotated");
        }
    }
}
