use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[tokio::test]
async fn confidential_client_recovers_without_replacing_the_grant_or_the_reward_owner() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let tw = crate::App::new(dir.path()).0.twitch;
    tw.apply_client_id("client").await?;
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let base = mock_server(
        Router::new()
            .route(
                "/validate",
                get(|h: HeaderMap| async move {
                    if h["authorization"] == "OAuth new" {
                        (StatusCode::OK, account())
                    } else {
                        (StatusCode::UNAUTHORIZED, Json(Value::Null))
                    }
                }),
            )
            .route(
                "/token",
                post(
                    move |axum::Form(form): axum::Form<HashMap<String, String>>| {
                        let n = count.fetch_add(1, Ordering::SeqCst);
                        async move {
                            assert_eq!(form["client_id"], "client");
                            assert_eq!(
                                form["refresh_token"],
                                if n < 3 { "once" } else { "rotated" }
                            );
                            match form.get("client_secret").map(String::as_str) {
                                None => (
                                    StatusCode::BAD_REQUEST,
                                    Json(json!({"message":"missing client secret"})),
                                ),
                                Some("my-test-secret") => (
                                    StatusCode::OK,
                                    Json(json!({"access_token":"new","refresh_token":"rotated"})),
                                ),
                                _ => (
                                    StatusCode::UNAUTHORIZED,
                                    Json(json!({"message":"invalid client secret"})),
                                ),
                            }
                        }
                    },
                ),
            ),
    )
    .await?;
    credentials::save(
        &tw.path(),
        &json!({"access_token":"old","refresh_token":"once"}),
    )?;
    let mut api = Api::mock(tw.path(), base.clone())?;
    let err = timeout(Duration::from_secs(2), tw.login(&mut api, false))
        .await?
        .unwrap_err();
    assert!(err.to_string().contains("Client Secret"));
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(
        credentials::read(&tw.path())?.unwrap()["refresh_token"],
        "once"
    );
    credentials::set_secret(&tw.path(), "client", "wrong")?;
    let err = tw.login(&mut api, false).await.unwrap_err();
    assert!(!err.to_string().contains("wrong"));
    credentials::set_secret(&tw.path(), "client", "my-test-secret")?;
    assert!(tw.login(&mut api, false).await?);
    assert_eq!(
        credentials::read(&tw.path())?.unwrap()["refresh_token"],
        "rotated"
    );
    assert!(!std::fs::read_to_string(dir.path().join("player.json"))?.contains("my-test-secret"));
    assert!(!tw.state().to_string().contains("my-test-secret"));
    assert!(!tw.path().exists());
    let mut restart = Api::mock(tw.path(), base.clone())?;
    assert!(restart.login(false, |_, _| panic!()).await?);
    assert_eq!(requests.load(Ordering::SeqCst), 3);
    // The following expiry must use the new grant and the stored app
    // secret without a second prompt, even after a process restart.
    credentials::save(
        &tw.path(),
        &json!({"access_token":"expired","refresh_token":"rotated"}),
    )?;
    let mut expired = Api::mock(tw.path(), base)?;
    assert!(tw.login(&mut expired, false).await?);
    assert_eq!(requests.load(Ordering::SeqCst), 4);
    assert_eq!(
        credentials::secret(&tw.path(), "client")?.as_deref(),
        Some("my-test-secret")
    );
    assert!(credentials::secret(&tw.path(), "other")?.is_none());
    tw.apply_client_id("other").await?;
    assert!(credentials::secret(&tw.path(), "client")?.is_none());
    Ok(())
}

#[tokio::test]
async fn secret_repair_is_bound_to_the_failed_client_and_player_instance() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tw = crate::App::new(dir.path()).0.twitch;
    tw.apply_client_id("client").await?;
    let instance = tw.engine.lock().instance;
    let mut payload = json!({"cmd":"tw_login","client_id":"client","client_secret":"example","instance":instance});
    assert!(tw.command(&payload).await.is_err());
    tw.state.lock().client_issue = Some(ClientIssue::MissingSecret);
    assert_eq!(tw.state()["secret_required"], true);
    assert_eq!(tw.state()["busy"], false);
    payload["client_id"] = json!("other");
    assert!(tw.command(&payload).await.is_err());
    payload["client_id"] = json!("client");
    payload["instance"] = Value::Null;
    assert!(tw.command(&payload).await.is_err());
    assert!(credentials::secret(&tw.path(), "client")?.is_none());
    assert_eq!(tw.client_id(), "client");
    Ok(())
}

#[tokio::test]
async fn cancelled_refresh_finishes_once_and_the_next_launch_uses_the_rotated_grant() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let tw = crate::App::new(dir.path()).0.twitch;
    let count = Arc::new(AtomicUsize::new(0));
    let attempts = count.clone();
    let (sent, mut entered) = tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(Notify::new());
    let gate = release.clone();
    let routes = Router::new()
        .route(
            "/validate",
            get(|h: HeaderMap| async move {
                if h["authorization"] == "OAuth new" {
                    let mut profile = account();
                    profile.0["scopes"] = json!(["channel:manage:redemptions"]);
                    profile.0["expires_in"] = json!(42);
                    (StatusCode::OK, profile)
                } else {
                    (StatusCode::UNAUTHORIZED, Json(Value::Null))
                }
            }),
        )
        .route(
            "/token",
            post(move || {
                let gate = gate.clone();
                let sent = sent.clone();
                let n = attempts.fetch_add(1, Ordering::SeqCst);
                async move {
                    assert_eq!(n, 0);
                    sent.send(()).unwrap();
                    gate.notified().await;
                    Json(json!({"access_token":"new","refresh_token":"rotated"}))
                }
            }),
        );
    let base = mock_server(routes).await?;
    write_json(
        &tw.path(),
        &json!({"access_token":"old","refresh_token":"once"}),
    )?;
    let mut api = Api::mock(tw.path(), base.clone())?;
    api.rotation = tw.rotation.clone();
    api.bid = "account".into();
    let pending = tokio::spawn(async move { api.revalidate().await });
    timeout(Duration::from_secs(2), entered.recv())
        .await?
        .unwrap();
    pending.abort();
    let _ = pending.await;
    assert!(tw.rotation.try_lock().is_err());
    release.notify_one();
    timeout(Duration::from_secs(3), tw.shutdown()).await?;
    let mut next = Api::mock(tw.path(), base)?;
    assert!(next.login(false, |_, _| panic!()).await?);
    assert_eq!(next.validation_delay(), Duration::from_secs(43));
    assert_eq!(
        credentials::read(&tw.path())?.unwrap()["refresh_token"],
        "rotated"
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn only_confirmed_refresh_rejection_ends_the_session() -> Result<()> {
    for (response, permanent) in [
        (json!({"message":"unexpected upstream response"}), false),
        (json!({"message":"Invalid refresh token"}), true),
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("player_token.json");
        write_json(
            &path,
            &json!({"access_token":"old","refresh_token":"saved"}),
        )?;
        let routes = Router::new()
            .route("/validate", get(|| async { StatusCode::UNAUTHORIZED }))
            .route(
                "/token",
                post(move || async move { (StatusCode::BAD_REQUEST, Json(response)) }),
            );
        let api = Api::mock(path, mock_server(routes).await?)?;
        let result = api.revalidate().await;
        if permanent {
            assert!(!result?);
        } else {
            assert!(result.is_err());
        }
    }
    Ok(())
}

#[tokio::test]
async fn endpoint_permission_failure_does_not_rotate_a_valid_login() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("player_token.json");
    write_json(
        &path,
        &json!({"access_token":"saved","refresh_token":"once"}),
    )?;
    let routes = Router::new()
        .route("/validate", get(|| async { account() }))
        .route("/chat", get(|| async { StatusCode::UNAUTHORIZED }))
        .route(
            "/token",
            post(|| async { Json(json!({"access_token":"unexpected"})) }),
        );
    let mut api = Api::mock(path.clone(), mock_server(routes).await?)?;
    assert!(api.login(false, |_, _| panic!()).await?);
    assert!(
        api.request(Method::GET, "/chat", &[], Value::Null)
            .await
            .is_err()
    );
    assert_eq!(credentials::read(&path)?.unwrap()["access_token"], "saved");
    Ok(())
}

#[tokio::test]
async fn fulfillment_before_add_plays_once_without_refund() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tw, _) = mock_twitch(dir.path(), Router::new()).await?;
    let (tx, _) = tokio::sync::mpsc::channel(10);
    let mut inbox = eventsub::Inbox::new(&tx);
    tw.notification(
        &json!({
            "subscription":{"type":"channel.channel_points_custom_reward_redemption.update"},
            "event":{"id":"paid","status":"fulfilled","reward":{"id":"mine"}}
        }),
        &mut inbox,
    );
    add(&tw, "paid", "unfulfilled");
    assert!(
        tw.redeem(&json!({"id":"paid","reward":{"id":"mine"}}))
            .is_none()
    );
    tw.engine.lock().cancel_orders();
    assert!(tw.state.lock().pending.is_empty());
    assert!(tw.engine.lock().pending_answers().is_empty());
    assert_eq!(
        tw.engine.lock().history()["items"][0]["status"],
        "fulfilled"
    );
    Ok(())
}

#[tokio::test]
async fn socket_announces_live_purchase_before_slow_helix_and_merges_in_time_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (begin, wait) = (started.clone(), release.clone());
    let routes = Router::new()
        .route(
            "/eventsub/subscriptions",
            post(|| async { Json(json!({})) }),
        )
        .route(
            REDEMPTIONS,
            get(move || async move {
                begin.notify_one();
                wait.notified().await;
                Json(json!({"data":[
                    {"id":"live","reward":{"id":"mine"},"redeemed_at":"2026-03-01T10:00:00.1Z"},
                    {"id":"old","reward":{"id":"mine"},"redeemed_at":"2026-03-01T11:00:00+01:00"}
                ]}))
            }),
        );
    let (tw, api) = mock_twitch(dir.path(), routes).await?;
    let ws = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}", ws.local_addr()?);
    let (done, finish) = tokio::sync::oneshot::channel::<()>();
    let sender = tokio::spawn(async move {
        let mut socket = accept_async(ws.accept().await.unwrap().0).await.unwrap();
        let welcome =
            json!({"metadata":{"message_type":"session_welcome"},"payload":{"session":{"id":"s"}}});
        socket
            .send(Message::Text(welcome.to_string().into()))
            .await
            .unwrap();
        started.notified().await;
        let notification = json!({"metadata":{"message_type":"notification"},"payload":{
            "subscription":{"type":"channel.channel_points_custom_reward_redemption.add"},
            "event":{"id":"live","reward":{"id":"mine"},"redeemed_at":"2026-03-01T10:00:00.1Z"}
        }});
        socket
            .send(Message::Text(notification.to_string().into()))
            .await
            .unwrap();
        finish.await.unwrap();
    });
    let (tx, mut rx) = tokio::sync::mpsc::channel(10);
    let session = tw.session(&api, &url, &tx);
    tokio::select! {
        outcome=session=>panic!("socket closed before merge: {outcome:?}"),
        result=timeout(Duration::from_secs(2),async {
            while tw.engine.lock().order_count() != 1 { sleep(Duration::from_millis(5)).await; }
            assert!(rx.try_recv().is_err());
            release.notify_one();
            assert_eq!(rx.recv().await.unwrap().0, "old");
            assert_eq!(rx.recv().await.unwrap().0, "live");
            assert!(rx.try_recv().is_err());
        })=>result?,
    }
    done.send(()).unwrap();
    sender.await?;
    Ok(())
}

#[tokio::test]
async fn partial_restore_processes_healthy_reward_while_other_one_is_stalled() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let stalled = Arc::new(Notify::new());
    let wait = stalled.clone();
    let routes = Router::new()
        .route(
            REDEMPTIONS,
            get(move |Query(q): Query<HashMap<String, String>>| async move {
                if q["reward_id"] == "slow" {
                    wait.notified().await;
                    return (StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null));
                }
                (
                    StatusCode::OK,
                    Json(json!({"data":[{"id":"offline","reward":{"id":"mine"}}]})),
                )
            }),
        )
        .route(
            REWARDS,
            get(|| async { Json(json!({"data":[{"id":"mine"},{"id":"slow"}]})) }),
        );
    let (tw, api) = mock_twitch(dir.path(), routes).await?;
    tw.state.lock().rewards.push(json!({"id":"slow"}));
    let restore = tw.restore(&api);
    tokio::pin!(restore);
    tokio::select! {
        _=&mut restore=>panic!("slow reward did not block"),
        result=timeout(Duration::from_secs(1),async {
            while !tw.state.lock().pending.contains_key("offline") { sleep(Duration::from_millis(5)).await; }
        })=>result?,
    }
    assert_eq!(tw.state.lock().pending["offline"].answer, Some(false));
    stalled.notify_one();
    restore.await?;
    assert!(tw.state.lock().restoring.contains("slow"));
    Ok(())
}

#[tokio::test]
async fn failed_reward_save_retries_only_the_write_and_offers_relinking() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let creates = Arc::new(AtomicUsize::new(0));
    let calls = creates.clone();
    let routes = Router::new().route(REWARDS, post(move || async move {
        calls.fetch_add(1, Ordering::SeqCst);
        Json(json!({"data":[{"id":"new"}]}))
    }).get(|| async {
        Json(json!({"data":[{"id":"new"},{"id":"lost","should_redemptions_skip_request_queue":true}]}))
    }));
    let (tw, _) = mock_twitch(dir.path(), routes).await?;
    let path = dir.path().join("player.json");
    std::fs::rename(&path, dir.path().join("original.json"))?;
    std::fs::create_dir(&path)?;
    let create = json!({"cmd":"tw_create", "title":"Test"});
    assert!(tw.command(&create).await.is_err());
    assert_eq!(tw.state()["unsaved"], true);
    assert!(tw.command(&create).await.is_err());
    std::fs::remove_dir(&path)?;
    tw.command(&json!({"cmd":"tw_save"})).await?;
    assert_eq!(creates.load(Ordering::SeqCst), 1);
    assert_eq!(tw.state()["unsaved"], false);
    assert_eq!(read_json(&path, Value::Null)["rewards"], json!(["new"]));
    tw.command(&json!({"cmd":"tw_refresh"})).await?;
    assert_eq!(tw.ids(), ["new"]);
    assert_eq!(tw.state()["unlinked"][0]["auto_fulfill"], true);
    tw.command(&json!({"cmd":"tw_link","rid":"lost"})).await?;
    assert_eq!(tw.ids(), ["new", "lost"]);
    assert_eq!(
        read_json(&path, Value::Null)["rewards"],
        json!(["new", "lost"])
    );
    Ok(())
}

#[tokio::test]
async fn ambiguous_disable_response_restores_enabled_reward() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let enabled = Arc::new(AtomicBool::new(true));
    let change = enabled.clone();
    let read = enabled.clone();
    let routes = Router::new().route(
        REWARDS,
        patch(move |Json(body): Json<Value>| async move {
            if body["is_enabled"] == false {
                change.store(false, Ordering::SeqCst);
                // Applied on the server, but the JSON response was truncated.
                "{"
            } else {
                change.store(true, Ordering::SeqCst);
                "{}"
            }
        })
        .get(move || async move {
            Json(json!({"data":[{"id":"mine","is_enabled":read.load(Ordering::SeqCst)}]}))
        }),
    );
    let (tw, _) = mock_twitch(dir.path(), routes).await?;
    assert!(
        tw.command(&json!({"cmd":"tw_delete","rid":"mine"}))
            .await
            .is_err()
    );
    assert!(enabled.load(Ordering::SeqCst));
    Ok(())
}

#[tokio::test]
async fn auto_login_retries_a_transient_validation_error() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tw = crate::App::new(dir.path()).0.twitch;
    let attempts = Arc::new(AtomicUsize::new(0));
    let count = attempts.clone();
    let base = mock_server(Router::new().route(
        "/validate",
        get(move || {
            let n = count.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 0 {
                    (StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null))
                } else {
                    (StatusCode::OK, account())
                }
            }
        }),
    ))
    .await?;
    write_json(&tw.path(), &json!({"access_token":"saved"}))?;
    let mut api = Api::mock(tw.path(), base)?;
    assert!(timeout(Duration::from_secs(3), tw.login(&mut api, false)).await??);
    assert_eq!(api.login, "streamer");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    Ok(())
}

#[tokio::test]
async fn blocked_credential_store_preserves_legacy_then_saves_rotated_token_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tw = crate::App::new(dir.path()).0.twitch;
    let attempts = Arc::new(AtomicUsize::new(0));
    let count = attempts.clone();
    let base = mock_server(
        Router::new()
            .route(
                "/validate",
                get(|h: HeaderMap| async move {
                    if h["authorization"] == "OAuth new" {
                        (StatusCode::OK, account())
                    } else {
                        (StatusCode::UNAUTHORIZED, Json(Value::Null))
                    }
                }),
            )
            .route(
                "/token",
                post(move || async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"access_token":"new","refresh_token":"rotated"}))
                }),
            ),
    )
    .await?;
    write_json(
        &tw.path(),
        &json!({"access_token":"old","refresh_token":"old-refresh"}),
    )?;
    let blocked = tw.path().with_extension("blocked");
    std::fs::write(&blocked, "")?;
    let mut api = Api::mock(tw.path(), base)?;
    assert!(tw.login(&mut api, false).await?);
    assert!(credentials::read(&tw.path())?.is_none());
    assert_eq!(read_json(&tw.path(), Value::Null)["access_token"], "old");
    std::fs::remove_file(blocked)?;
    let retry = tw.persist_login(&api);
    tokio::select! {
        _=retry=>panic!("persistence loop exited"),
        result=timeout(Duration::from_secs(3), async {
            while tw.path().exists() {
                sleep(Duration::from_millis(20)).await;
            }
        })=>result?,
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert_eq!(
        credentials::read(&tw.path())?.unwrap()["refresh_token"],
        "rotated"
    );
    Ok(())
}

#[tokio::test]
async fn shutdown_records_pending_validation_before_helix_reply() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let history = dir.path().join("history.json");
    let routes = Router::new().route(
        REDEMPTIONS,
        patch(move |Json(body): Json<Value>| async move {
            let rows = read_json(&history, Value::Null);
            assert_eq!(rows[0]["oid"], "in-flight");
            assert_eq!(rows[0]["broadcaster_id"], "account");
            assert_eq!(rows[0]["reward_id"], "mine");
            assert_eq!(rows[0]["decision"], "refund");
            assert_eq!(rows[0]["status"], "pending");
            assert_eq!(body["status"], "CANCELED");
            Json(json!({"data":[{"id":"in-flight","status":"CANCELED"}]}))
        }),
    );
    let (tw, _) = mock_twitch(dir.path(), routes).await?;
    tw.redeem(
        &json!({"id":"in-flight","reward":{"id":"mine"},"user_name":"viewer","user_input":"song"}),
    )
    .unwrap();
    tw.shutdown().await;
    assert_eq!(tw.engine.lock().history()["items"][0]["status"], "refund");
    Ok(())
}

#[tokio::test]
async fn exact_open_status_resends_a_legacy_refund_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    write_json(
        &dir.path().join("history.json"),
        &json!([
            {"id":1,"status":"pending","decision":"refund","oid":"x"}
        ]),
    )?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let routes = Router::new().route(
        REDEMPTIONS,
        get(|Query(q): Query<HashMap<String, String>>| async move {
            if q.contains_key("status") {
                Json(json!({"data":[]}))
            } else {
                assert_eq!(q["id"], "x");
                Json(json!({"data":[
                    {"id":"x","status":"UNFULFILLED"},
                    {"id":"x","status":"unfulfilled"},
                    {"id":"unexpected","status":"UNFULFILLED"}
                ]}))
            }
        })
        .patch(
            move |Query(q): Query<HashMap<String, String>>, Json(body): Json<Value>| async move {
                tx.send((q, body)).unwrap();
                Json(json!({"data":[{"id":"x","status":"CANCELED"}]}))
            },
        ),
    );
    let (tw, api) = mock_twitch(dir.path(), routes).await?;
    tw.restore(&api).await?;
    let (missed, retry) = tw.scan(&api).await;
    assert!(missed.is_empty() && !retry);
    assert_eq!(tw.state.lock().pending.len(), 1);
    assert_eq!(tw.state.lock().pending["x"].answer, Some(false));
    timeout(Duration::from_secs(2), tw.drain_answers(&api)).await?;
    let (q, body) = rx.try_recv()?;
    assert_eq!(q["id"], "x");
    assert_eq!(q["reward_id"], "mine");
    assert_eq!(body["status"], "CANCELED");
    assert!(rx.try_recv().is_err());
    let history = tw.engine.lock().history();
    assert_eq!(history["items"].as_array().unwrap().len(), 1);
    assert_eq!(history["items"][0]["status"], "refund");
    Ok(())
}

#[tokio::test]
async fn restarted_decision_checks_only_its_own_reward_and_retries_missing_status() -> Result<()> {
    let dir = tempfile::tempdir()?;
    {
        let (tw, _) = mock_twitch(dir.path(), Router::new()).await?;
        tw.redeem(&json!({"id":"x","reward":{"id":"mine"}}))
            .unwrap();
        tw.engine.lock().reject_order("x", "test");
        let history = tw.engine.lock().history();
        assert!(history["items"][0].get("reward_id").is_none());
        assert!(history["items"][0].get("broadcaster_id").is_none());
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let routes = Router::new().route(
        REDEMPTIONS,
        get(move |Query(q): Query<HashMap<String, String>>| async move {
            if q.contains_key("status") {
                return Json(json!({"data":[]}));
            }
            assert_eq!(q["reward_id"], "mine");
            assert_eq!(q["broadcaster_id"], "account");
            assert_eq!(q["id"], "x");
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                Json(json!({"data":[]}))
            } else {
                Json(json!({"data":[{"id":"x","status":"UNFULFILLED"}]}))
            }
        }),
    );
    let (tw, api) = mock_twitch(dir.path(), routes).await?;
    tw.state.lock().rewards.push(json!({"id":"other"}));
    assert!(tw.scan(&api).await.1);
    assert!(tw.state.lock().pending.is_empty());
    let (missed, retry) = tw.scan(&api).await;
    assert!(missed.is_empty() && !retry);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(tw.state.lock().pending["x"].rid, "mine");
    assert_eq!(tw.state.lock().pending["x"].answer, Some(false));
    Ok(())
}

#[tokio::test]
async fn eventsub_redelivery_before_scan_does_not_play_a_saved_decision_again() -> Result<()> {
    let dir = tempfile::tempdir()?;
    write_json(
        &dir.path().join("history.json"),
        &json!([
            {"id":1,"status":"pending","decision":"played","oid":"x",
                "broadcaster_id":"account","reward_id":"mine"}
        ]),
    )?;
    let (tw, _) = mock_twitch(dir.path(), Router::new()).await?;
    tw.state.lock().rewards.push(json!({"id":"another"}));
    let (tx, mut rx) = tokio::sync::mpsc::channel(10);
    let mut inbox = eventsub::Inbox::new(&tx);
    for (owner, reward) in [("other", "mine"), ("account", "another")] {
        tw.notification(&json!({
            "subscription":{"type":"channel.channel_points_custom_reward_redemption.update"},
            "event":{"id":"x","status":"canceled","broadcaster_user_id":owner,"reward":{"id":reward}}
        }), &mut inbox);
    }
    assert_eq!(tw.engine.lock().pending_answers(), [("x".into(), true)]);
    for reward in ["another", "mine", "mine"] {
        tw.notification(
            &json!({
                "subscription":{"type":"channel.channel_points_custom_reward_redemption.add"},
                "event":{"id":"x","status":"unfulfilled","reward":{"id":reward}}
            }),
            &mut inbox,
        );
    }
    assert!(rx.try_recv().is_err());
    assert_eq!(tw.engine.lock().order_count(), 0);
    assert_eq!(tw.state.lock().pending["x"].rid, "mine");
    assert_eq!(tw.state.lock().pending["x"].answer, Some(true));
    Ok(())
}

#[tokio::test]
async fn missing_reward_requires_its_owners_complete_list_before_closing_a_decision() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let history = dir.path().join("history.json");
    write_json(
        &history,
        &json!([
            {"id":1,"status":"pending","decision":"played","oid":"mine",
                "broadcaster_id":"account","reward_id":"removed"},
            {"id":2,"status":"pending","decision":"refund","oid":"foreign",
                "broadcaster_id":"another","reward_id":"removed"},
            {"id":3,"status":"pending","decision":"refund","oid":"legacy"},
            {"id":4,"status":"pending","decision":"refund","oid":"second",
                "broadcaster_id":"account","reward_id":"removed"}
        ]),
    )?;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let routes = Router::new()
        .route(
            REWARDS,
            get(move |Query(q): Query<HashMap<String, String>>| async move {
                assert_eq!(q["broadcaster_id"], "account");
                if q.contains_key("only_manageable_rewards") {
                    return (StatusCode::OK, Json(json!({"data":[]})));
                }
                let rows = match count.fetch_add(1, Ordering::SeqCst) {
                    0 => return (StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null)),
                    1 => json!([{"id":"other","broadcaster_id":"another"}]),
                    2 => json!([{"id":"removed","broadcaster_id":"account"}]),
                    _ => json!([]),
                };
                (StatusCode::OK, Json(json!({"data":rows})))
            }),
        )
        .route(
            REDEMPTIONS,
            get(
                |axum::extract::RawQuery(q): axum::extract::RawQuery| async move {
                    let query = q.unwrap();
                    let mut ids: Vec<_> = url::form_urlencoded::parse(query.as_bytes())
                        .filter(|(k, _)| k == "id")
                        .map(|(_, v)| v.into_owned())
                        .collect();
                    ids.sort();
                    assert_eq!(ids, ["mine", "second"]);
                    Json(json!({"data":[]}))
                },
            ),
        );
    let (tw, api) = mock_twitch(dir.path(), routes).await?;
    tw.refresh(&api).await?;
    assert!(tw.ids().is_empty());
    let revision = tw.engine.lock().history()["rev"].as_u64().unwrap();
    for _ in 0..3 {
        assert!(tw.scan(&api).await.1);
        assert_eq!(tw.engine.lock().pending_answers().len(), 4);
    }
    assert!(!tw.scan(&api).await.1);
    assert!(!tw.scan(&api).await.1);
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let rows = read_json(&history, Value::Null);
    assert_eq!(rows[0]["status"], "unconfirmed");
    assert_eq!(rows[1]["status"], "pending");
    assert_eq!(rows[2]["status"], "pending");
    assert_eq!(rows[3]["status"], "unconfirmed");
    assert_eq!(tw.engine.lock().history()["rev"], revision + 1);
    Ok(())
}

#[tokio::test]
async fn missing_redemption_only_stops_retry_when_reward_is_gone() -> Result<()> {
    for gone in [false, true] {
        let dir = tempfile::tempdir()?;
        let routes = Router::new()
            .route(
                REDEMPTIONS,
                patch(|| async { StatusCode::NOT_FOUND }).get(|| async { StatusCode::NOT_FOUND }),
            )
            .route(
                REWARDS,
                get(move || async move {
                    Json(if gone {
                        json!({"data":[]})
                    } else {
                        json!({"data":[{"id":"mine"}]})
                    })
                }),
            );
        let (tw, api) = mock_twitch(dir.path(), routes).await?;
        tw.engine.lock().offline_refund("x", "viewer", "song", None);
        assert!(tw.reserve("x", "mine"));
        tw.answer("x", false);
        let done = timeout(Duration::from_millis(500), tw.drain_answers(&api)).await;
        assert_eq!(done.is_ok(), gone);
        assert_eq!(tw.state.lock().pending.is_empty(), gone);
        assert_eq!(
            tw.engine.lock().history()["items"][0]["status"],
            if gone { "unconfirmed" } else { "pending" }
        );
    }
    Ok(())
}

fn add(tw: &Twitch, id: &str, status: &str) {
    let (oid, text, _) = tw
        .redeem(&json!({"id":id,"reward":{"id":"mine"},"status":status,"user_input":"song"}))
        .unwrap();
    let track = json!({"url":"https://youtube.com/watch?v=test","title":"song","duration":120});
    tw.engine.lock().commit_order(oid, text, Ok((track, None)));
    assert_eq!(
        tw.engine.lock().snapshot()["queue"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn manual_cancellation_removes_queued_or_checking_and_fulfilled_cannot_refund() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let (tw, _) = mock_twitch(dir.path(), Router::new()).await?;
    let (tx, _) = tokio::sync::mpsc::channel(10);
    let mut inbox = eventsub::Inbox::new(&tx);
    add(&tw, "queued", "unfulfilled");
    tw.redeem(&json!({"id":"checking","reward":{"id":"mine"}}))
        .unwrap();
    for id in ["queued", "checking"] {
        tw.notification(
            &json!({
                "subscription":{"type":"channel.channel_points_custom_reward_redemption.update"},
                "event":{"id":id,"status":"canceled","reward":{"id":"mine"}}
            }),
            &mut inbox,
        );
    }
    tw.engine.lock().commit_order(
        "checking".into(),
        "song".into(),
        Err(anyhow::anyhow!("late")),
    );
    assert_eq!(tw.engine.lock().order_count(), 0);
    assert_eq!(
        tw.engine.lock().history()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    add(&tw, "done", "fulfilled");
    tw.engine.lock().cancel_orders();
    assert!(tw.state.lock().pending.is_empty());
    assert!(tw.engine.lock().pending_answers().is_empty());
    assert_eq!(
        tw.engine.lock().history()["items"][0]["status"],
        "fulfilled"
    );
    Ok(())
}

#[tokio::test]
async fn empty_status_retries_live_orders_only_until_twitch_accounts_for_them() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let routes = Router::new().route(
        REDEMPTIONS,
        get(move |Query(q): Query<HashMap<String, String>>| {
            let count = count.clone();
            async move {
                if q.contains_key("status") {
                    return Json(json!({"data":[]}));
                }
                let statuses = match count.fetch_add(1, Ordering::SeqCst) {
                    1 => json!([{"id":"queued","status":"CANCELED"}]),
                    2 => json!([{"id":"open","status":"UNFULFILLED"}]),
                    _ => json!([]),
                };
                Json(json!({"data":statuses}))
            }
        }),
    );
    let (tw, api) = mock_twitch(dir.path(), routes).await?;
    tw.engine
        .lock()
        .offline_refund("other-channel", "user", "title", None);
    add(&tw, "queued", "unfulfilled");
    assert!(tw.scan(&api).await.1);
    assert_eq!(tw.engine.lock().order_count(), 1);
    assert!(!tw.scan(&api).await.1);
    assert_eq!(tw.engine.lock().order_count(), 0);
    assert_eq!(
        tw.engine.lock().pending_answers(),
        [("other-channel".into(), false)]
    );
    add(&tw, "open", "unfulfilled");
    assert!(!tw.scan(&api).await.1);
    assert_eq!(tw.engine.lock().order_count(), 1);
    Ok(())
}

#[tokio::test]
async fn scan_drops_confirmed_cancellation_and_deleted_reward_but_keeps_live_ones() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let routes = Router::new()
        .route(
            REDEMPTIONS,
            get(|Query(q): Query<HashMap<String, String>>| async move {
                if q["reward_id"] == "gone" {
                    return (StatusCode::NOT_FOUND, Json(Value::Null));
                }
                let row = if q.contains_key("status") {
                    json!({"id":"new","reward":{"id":"mine"}})
                } else {
                    json!({"id":"queued","status":"CANCELED"})
                };
                (StatusCode::OK, Json(json!({"data":[row]})))
            }),
        )
        .route(
            REWARDS,
            get(|| async { Json(json!({"data":[{"id":"mine"}]})) }),
        );
    let (tw, api) = mock_twitch(dir.path(), routes).await?;
    tw.state.lock().rewards.push(json!({"id":"gone"}));
    add(&tw, "queued", "unfulfilled");
    let (missed, retry) = tw.scan(&api).await;
    assert!(!retry);
    assert_eq!(tw.ids(), ["mine"]);
    assert_eq!(missed.len(), 1);
    assert_eq!(missed[0]["id"], "new");
    assert_eq!(tw.engine.lock().order_count(), 0);
    Ok(())
}
