use super::*;
use crate::{App, vault};
use axum::{Form, Json, Router, routing::post};
use std::collections::HashMap;

#[tokio::test]
async fn public_login_and_rotating_credentials_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let hub = &app.donations;
    let link = &hub.links["donatex"];
    app.inner.lock().s["port"] = json!(6117);
    let public_id = "player-demo_123";
    let url = hub.dx.lock().authorize(public_id, 6117).unwrap();
    let args: HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(url.host_str(), Some("donatex.gg"));
    assert_eq!(url.path(), "/api/connect/authorize");
    assert_eq!(
        args["redirect_uri"],
        "http://127.0.0.1:6117/donations/donatex"
    );
    assert_eq!(hub.summary()["donatex_redirect"], args["redirect_uri"]);
    assert_eq!(args["code_challenge_method"], "S256");
    assert_eq!(args["response_type"], "code");
    assert_eq!(args["scope"], "openid offline_access donations.subscribe");
    assert!(!args.contains_key("code_verifier") && !args.contains_key("client_secret"));
    let expected = args["code_challenge"].clone();
    let token_handler = move |Form(form): Form<HashMap<String, String>>| {
        let expected = expected.clone();
        async move {
            assert_eq!(form["client_id"], public_id);
            assert!(!form.contains_key("client_secret"));
            let step = match form["grant_type"].as_str() {
                "authorization_code" => {
                    assert_eq!(
                        form["redirect_uri"],
                        "http://127.0.0.1:6117/donations/donatex"
                    );
                    assert_eq!(form["code"], "one-use-code");
                    let hash = digest(&SHA256, form["code_verifier"].as_bytes());
                    assert_eq!(expected, URL_SAFE_NO_PAD.encode(hash));
                    1
                }
                "refresh_token" => {
                    assert_eq!(form["refresh_token"], "refresh-1");
                    2
                }
                _ => panic!("unexpected grant"),
            };
            Json(json!({
                "access_token": format!("access-{step}"),
                "refresh_token": format!("refresh-{step}"),
                "expires_in": 3600, "scope": SCOPE, "token_type": "Bearer"
            }))
        }
    };
    let routes = Router::new().route("/token", post(token_handler));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/token", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let data = json!({"state":args["state"],"code":"one-use-code"});
    assert!(
        complete(
            &hub.dx,
            link,
            &json!({"state":"wrong","code":"a"}),
            &endpoint
        )
        .await
        .is_err()
    );
    complete(&hub.dx, link, &data, &endpoint).await.unwrap();
    assert!(complete(&hub.dx, link, &data, &endpoint).await.is_err());
    assert_eq!(link.key.borrow().as_deref(), Some("access-1"));
    assert!(!rotate(&hub.dx, link, "access-1", &endpoint).await.unwrap());
    Arc::get_mut(hub.dx.lock().grant.as_mut().unwrap())
        .unwrap()
        .expires_at = now() + 5;
    assert!(rotate(&hub.dx, link, "access-1", &endpoint).await.unwrap());
    let stored = vault::read(&link.path).unwrap().unwrap();
    assert_eq!(stored["access_token"], "access-2");
    assert_eq!(stored["refresh_token"], "refresh-2");
    assert!(!hub.summary().to_string().contains("access-2"));
    assert!(!hub.summary().to_string().contains("refresh-2"));
    let (restart, _) = App::new(dir.path());
    assert_eq!(
        restart.donations.links["donatex"].key.borrow().as_deref(),
        Some("access-2")
    );
    task.abort();
}

fn expired_grant() -> Grant {
    Grant {
        client_id: "client".into(),
        access_token: "access-1".into(),
        refresh_token: "refresh-1".into(),
        expires_at: now(),
    }
}

async fn mock_refresh(
    during_request: impl Fn() + Clone + Send + Sync + 'static,
) -> (String, tokio::task::JoinHandle<()>) {
    let handler = move |Form(form): Form<HashMap<String, String>>| {
        assert_eq!(form["refresh_token"], "refresh-1");
        during_request();
        async {
            Json(json!({"access_token":"access-2","refresh_token":"refresh-2","expires_in":3600}))
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/token", listener.local_addr().unwrap());
    let routes = Router::new().route("/token", post(handler));
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    (endpoint, server)
}

#[tokio::test]
async fn rotated_pair_stays_live_and_retries_only_the_vault_write_while_paused() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let hub = &app.donations;
    let link = &hub.links["donatex"];
    hub.dx.lock().save(link, 0, expired_grant()).unwrap();
    let blocked = link.path.with_extension("blocked");
    std::fs::write(&blocked, []).unwrap();
    let pending = hub.clone();
    let (endpoint, server) = mock_refresh(move || {
        // Opening a browser does not replace the active account yet.
        pending.dx.lock().authorize("other-client", 8735).unwrap();
    })
    .await;
    let worker = hub.start();
    assert!(rotate(&hub.dx, link, "access-1", &endpoint).await.unwrap());
    server.abort();
    assert_eq!(hub.summary()["sources"]["donatex"]["unsaved"], true);
    assert_eq!(link.key.borrow().as_deref(), Some("access-2"));
    assert!(hub.flush_donatex().is_err());
    assert_eq!(
        credentials::read(&link.path).unwrap().unwrap()["refresh_token"],
        "refresh-1"
    );
    assert!(!rotate(&hub.dx, link, "access-2", &endpoint).await.unwrap());
    let changes = link.key.subscribe();
    std::fs::remove_file(blocked).unwrap();
    tokio::time::timeout(Duration::from_secs(6), async {
        while hub.dx.lock().unsaved() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(!changes.has_changed().unwrap());
    assert_eq!(hub.summary()["sources"]["donatex"]["unsaved"], false);
    hub.shutdown(worker).await.unwrap();
    let (restart, _) = App::new(dir.path());
    let session = restart.donations.dx.lock();
    let saved = session.grant.as_ref().unwrap();
    assert_eq!(saved.access_token, "access-2");
    assert_eq!(saved.refresh_token, "refresh-2");
}

#[tokio::test]
async fn shutdown_flushes_a_pending_pair_before_the_next_retry() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let hub = &app.donations;
    let link = &hub.links["donatex"];
    let worker = hub.start();
    hub.dx.lock().publish(link, expired_grant(), true);
    hub.shutdown(worker).await.unwrap();
    assert!(!hub.dx.lock().unsaved());
    assert_eq!(
        credentials::read(&link.path).unwrap().unwrap()["refresh_token"],
        "refresh-1"
    );
}

#[tokio::test]
async fn late_refresh_cannot_replace_the_new_account() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let hub = &app.donations;
    let link = &hub.links["donatex"];
    hub.dx.lock().save(link, 0, expired_grant()).unwrap();
    let other = hub.clone();
    let (endpoint, server) = mock_refresh(move || {
        other
            .configure(&json!({"provider":"donatex","action":"connect","token":"replacement-key"}))
            .unwrap();
    })
    .await;
    assert!(rotate(&hub.dx, link, "access-1", &endpoint).await.unwrap());
    server.abort();
    assert_eq!(link.key.borrow().as_deref(), Some("replacement-key"));
    assert_eq!(
        credentials::read(&link.path).unwrap(),
        Some(json!("replacement-key"))
    );
    assert!(!hub.dx.lock().unsaved());
}

#[test]
fn pending_write_cannot_restore_an_account_after_disconnect_or_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let hub = &app.donations;
    let link = &hub.links["donatex"];
    for action in ["disconnect", "connect"] {
        hub.dx.lock().publish(link, expired_grant(), true);
        hub.configure(&json!({"provider":"donatex","action":action,"token":"external-key"}))
            .unwrap();
        assert!(!hub.dx.lock().unsaved());
        hub.flush_donatex().unwrap();
        let expected = (action == "connect").then_some("external-key");
        assert_eq!(link.key.borrow().as_deref(), expected);
        assert_eq!(
            credentials::read(&link.path).unwrap(),
            expected.map(Value::from)
        );
    }
}

#[test]
fn old_logins_and_late_replies_cannot_replace_the_selected_account() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let hub = &app.donations;
    let link = &hub.links["donatex"];
    let mut session = hub.dx.lock();
    assert!(session.authorize("invalid client", 8735).is_err());
    session.authorize("client", 8735).unwrap();
    let prior = json!(session.login.as_ref().unwrap().state);
    session.authorize("other", 8735).unwrap();
    assert!(session.take_login(&prior).is_err());
    let state = json!(session.login.as_ref().unwrap().state);
    session.login.as_mut().unwrap().started -= Duration::from_secs(605);
    assert!(session.take_login(&state).is_err());
    let generation = session.generation;
    drop(session);
    hub.configure(&json!({"provider":"donatex","action":"connect","token":"old-external-key"}))
        .unwrap();
    let late = Grant {
        access_token: "late".into(),
        client_id: "client".into(),
        refresh_token: "other".into(),
        expires_at: now() + 3600,
    };
    assert!(hub.dx.lock().save(link, generation, late).is_err());
    let (restart, _) = App::new(dir.path());
    assert_eq!(
        restart.donations.links["donatex"].key.borrow().as_deref(),
        Some("old-external-key")
    );
    hub.configure(&json!({"provider":"donatex","action":"disconnect"}))
        .unwrap();
    assert!(vault::read(&link.path).unwrap().is_none());
    assert!(link.key.borrow().is_none());
    // An in-flight refresh can fail after disconnect. Only a vault error is
    // actionable when the user has no saved login.
    *link.status.lock() = "renew";
    assert_eq!(hub.summary()["sources"]["donatex"]["status"], "off");
    *link.status.lock() = "vault";
    assert_eq!(hub.summary()["sources"]["donatex"]["status"], "vault");
}

#[test]
fn large_grants_survive_rotation_restart_and_disconnect() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let hub = &app.donations;
    let link = &hub.links["donatex"];
    let files = || {
        std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let before = files();
    let grant = |ch: &str| Grant {
        access_token: ch.repeat(2900),
        refresh_token: ch.repeat(3700),
        expires_at: now() + 3600,
        client_id: "public".into(),
    };
    let restart = || App::new(dir.path()).0;
    let verify = |ch: &str| {
        let copy = restart();
        let dx = copy.donations.dx.lock();
        let saved = dx.grant.as_ref().unwrap();
        assert!(saved.access_token == grant(ch).access_token);
        assert!(saved.refresh_token == grant(ch).refresh_token);
    };
    hub.dx.lock().save(link, 0, grant("x")).unwrap();
    verify("x");
    let blocked = link.path.with_extension("blocked");
    std::fs::write(&blocked, []).unwrap();
    assert!(hub.dx.lock().save(link, 0, grant("y")).is_err());
    verify("x");
    std::fs::remove_file(blocked).unwrap();
    hub.dx.lock().save(link, 0, grant("z")).unwrap();
    verify("z");
    // Simulate interruption while writing the next pair, before publishing it.
    vault::write(&link.path.with_extension("1-0.part"), &json!("staged")).unwrap();
    verify("z");
    hub.configure(&json!({"provider":"donatex","action":"disconnect"}))
        .unwrap();
    assert!(restart().donations.links["donatex"].key.borrow().is_none());
    assert_eq!(files(), before);
    for slot in 0..=1 {
        for i in 0..4 {
            let part = link.path.with_extension(format!("{slot}-{i}.part"));
            assert!(vault::read(&part).unwrap().is_none());
        }
    }
}
