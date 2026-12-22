use super::*;
use crate::store::{read_json, write_json};
use axum::{
    Json, Router,
    extract::Query,
    http::{HeaderMap, StatusCode},
    routing::{get, patch, post},
};
use futures_util::SinkExt;
use tokio_tungstenite::{accept_async, tungstenite::Message};

#[path = "recovery_tests.rs"]
mod recovery;

const REDEMPTIONS: &str = "/channel_points/custom_rewards/redemptions";

fn account() -> Json<Value> {
    Json(json!({
        "login":"streamer", "user_id":"account", "client_id":"client",
        "scopes":["channel:manage:redemptions","channel:read:redemptions"]
    }))
}

#[tokio::test]
async fn device_login_and_eventsub_welcome() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tw = crate::App::new(dir.path()).0.twitch;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let base = mock_server(
        Router::new()
            .route(
                "/device",
                post(|| async {
                    Json(json!({"device_code":"test_device","user_code":"ABCD","interval":1}))
                }),
            )
            .route(
                "/token",
                post(|| async { Json(json!({"access_token":"hello"})) }),
            )
            .route("/validate", get(|| async { account() }))
            .route(
                "/eventsub/subscriptions",
                post(move |h: HeaderMap, Json(data): Json<Value>| async move {
                    tx.send((h, data)).unwrap();
                    (StatusCode::ACCEPTED, Json(json!({})))
                }),
            ),
    )
    .await?;
    let mut api = Api::mock(tw.path(), base)?;
    assert!(!api.login(false, |_, _| panic!()).await?);
    let mut shown = false;
    assert!(
        api.login(true, |code, uri| {
            assert_eq!(uri, "https://www.twitch.tv/activate");
            assert_eq!(code, "ABCD");
            shown = true;
        })
        .await?
    );
    assert!(shown);
    assert!(api.revalidate().await?);

    let ws = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}", ws.local_addr()?);
    let (release, proceed) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let mut socket = accept_async(ws.accept().await.unwrap().0).await.unwrap();
        for (kind, session) in [
            ("session_welcome", json!({"id":"xyz"})),
            ("session_keepalive", Value::Null),
            (
                "session_reconnect",
                json!({"reconnect_url":"wss://example.test/next"}),
            ),
        ] {
            let frame = json!({"metadata":{"message_type":kind},"payload":{"session":session}});
            socket
                .send(Message::Text(frame.to_string().into()))
                .await
                .unwrap();
        }
        let mut next = accept_async(ws.accept().await.unwrap().0).await.unwrap();
        let event = json!({"metadata":{"message_type":"notification"},"payload":{
            "subscription":{"type":"channel.channel_points_custom_reward_redemption.add"},
            "event":{"id":"last","reward":{"id":"mine"},"user_name":"viewer","user_input":"song"}
        }});
        socket
            .send(Message::Text(event.to_string().into()))
            .await
            .unwrap();
        proceed.await.unwrap();
        let welcome = json!({"metadata":{"message_type":"session_welcome"},"payload":{"session":{"id":"second"}}});
        next.send(Message::Text(welcome.to_string().into()))
            .await
            .unwrap();
    });
    let (orders, mut arrivals) = tokio::sync::mpsc::channel(10);
    let mut conn = tw.subscribe(&api, &url).await?;
    let mut inbox = eventsub::Inbox::new(&orders);
    let api = Arc::new(api);
    tw.state.lock().api = Some(api.clone());
    tw.state.lock().rewards.push(json!({"id":"mine"}));
    let (next, ()) = timeout(Duration::from_secs(3), async {
        tokio::join!(tw.handoff(&mut conn, &url, &mut inbox), async {
            assert_eq!(arrivals.recv().await.unwrap().0, "last");
            release.send(()).unwrap();
        })
    })
    .await?;
    next?;
    server.await?;
    let (headers, sub) = rx.try_recv()?;
    assert_eq!(
        sub["type"],
        "channel.channel_points_custom_reward_redemption.add"
    );
    assert_eq!(
        rx.try_recv()?.1["type"],
        "channel.channel_points_custom_reward_redemption.update"
    );
    assert_eq!(headers["authorization"], "Bearer hello");
    assert_eq!(sub["condition"]["broadcaster_user_id"], "account");
    assert_eq!(
        sub["transport"],
        json!({"method":"websocket","session_id":"xyz"})
    );
    assert_eq!(tw.state()["online"], true);
    Ok(())
}

async fn mock_server(router: Router) -> Result<String> {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", tcp.local_addr()?);
    tokio::spawn(async move { axum::serve(tcp, router).await.unwrap() });
    Ok(base)
}

#[tokio::test]
async fn points_ineligible_waits_for_explicit_retry_and_preserves_login() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tw = crate::App::new(dir.path()).0.twitch;
    let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
    let base = mock_server(Router::new()
        .route(REWARDS, get(move || async move {
            tx.send(()).unwrap();
            (StatusCode::FORBIDDEN, Json(json!({"message":"The broadcaster must have partner or affiliate status."})))
        }))
        .route("/other", get(|| async {
            (StatusCode::FORBIDDEN, Json(json!({"message":"Missing scope"})))
        }))).await?;
    write_json(&tw.path(), &json!({"access_token":"test"}))?;
    let api = Arc::new(Api::mock(tw.path(), base)?);
    let unrelated = api
        .request(Method::GET, "/other", &[], Value::Null)
        .await
        .unwrap_err();
    assert!(!unrelated.is::<api::PointsUnavailable>());
    tw.state.lock().api = Some(api.clone());
    let listener = tw.listen(&api);
    tokio::pin!(listener);
    let check = async {
        for attempt in 0..2 {
            calls.recv().await.unwrap();
            while tw.presence()["points_unavailable"] != true {
                tokio::task::yield_now().await;
            }
            assert_eq!(tw.state()["points_unavailable"], true);
            assert!(tw.state.lock().api.is_some());
            assert_eq!(tw.engine.lock().snapshot()["notices"], json!([]));
            if attempt == 0 {
                assert!(
                    timeout(Duration::from_millis(1150), calls.recv())
                        .await
                        .is_err()
                );
                tw.command(&json!({"cmd":"tw_retry_points"})).await?;
            }
        }
        Ok(())
    };
    tokio::select! {
        _ = &mut listener => panic!("listener ended and would revoke the login"),
        result = timeout(Duration::from_secs(5), check) => result?,
    }
}

#[test]
fn reward_options() -> Result<()> {
    let body = reward_body(&json!({"title":"а".repeat(60), "cost":0, "cooldown":30, "prompt":""}))?;
    assert_eq!(body["title"], "а".repeat(45));
    assert_eq!(body["cost"], 1);
    assert_eq!(body["global_cooldown_seconds"], 30);
    assert_eq!(body["is_user_input_required"], true);
    assert_eq!(
        reward_body(&json!({"title":"Spin","no_input":true}))?["is_user_input_required"],
        false
    );
    assert_ne!(body["prompt"], "");
    assert!(reward_body(&json!({"title":"  "})).is_err());
    Ok(())
}

#[tokio::test]
async fn refresh_token_then_reset_on_client_change() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tw = crate::App::new(dir.path()).0.twitch;
    assert!(tw.command(&json!({"cmd":"tw_login"})).await.is_err());
    tw.apply_client_id(" client ").await?;
    let base = mock_server(
        Router::new()
            .route(
                "/validate",
                get(|h: HeaderMap| async move {
                    if h["authorization"] != "OAuth new" {
                        return (StatusCode::UNAUTHORIZED, Json(Value::Null));
                    }
                    (StatusCode::OK, account())
                }),
            )
            .route(
                "/token",
                post(|| async { Json(json!({"access_token":"new","refresh_token":"rotated"})) }),
            ),
    )
    .await?;
    write_json(
        &tw.path(),
        &json!({"access_token":"old","refresh_token":"refresh"}),
    )?;
    let mut api = Api::mock(tw.path(), base)?;
    assert!(api.login(false, |_, _| panic!()).await?);
    assert_eq!(
        credentials::read(&tw.path())?.unwrap()["refresh_token"],
        "rotated"
    );
    assert!(!tw.path().exists());
    assert!(tw.saved_login());
    tw.state.lock().api = Some(Arc::new(api));
    assert_eq!(tw.state()["login"], "streamer");
    tw.apply_client_id("new_client").await?;
    assert_eq!(tw.state()["login"], "");
    assert_eq!(tw.state()["client_id"], "new_client");
    assert!(credentials::read(&tw.path())?.is_none());
    assert!(!tw.path().exists());
    Ok(())
}

#[tokio::test]
async fn only_own_rewards_and_one_answer_per_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tw = crate::App::new(dir.path()).0.twitch;
    assert!(
        tw.command(&json!({"cmd":"tw_create","title":"test"}))
            .await
            .is_err()
    );
    let answers = Arc::new(Mutex::new(Vec::new()));
    let received = answers.clone();
    let reward = |Json(mut d): Json<Value>| async move {
        d["id"] = json!("own");
        Json(json!({"data":[d]}))
    };
    let rewards = post(reward)
        .get(|| async { Json(json!({"data":[{"id":"foreign"},{"id":"own"}]})) })
        .patch(reward)
        .delete(|| async { StatusCode::NO_CONTENT });
    let record = move |axum::extract::RawQuery(q): axum::extract::RawQuery,
                       Json(d): Json<Value>| async move {
        let q = q.unwrap();
        let mut rows = vec![];
        for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
            if k == "reward_id" {
                assert_eq!(v, "own");
            }
            if k == "id" {
                received.lock().push((v.to_string(), d["status"].clone()));
                rows.push(json!({"id":v, "status":d["status"]}));
            }
        }
        Json(json!({"data":rows}))
    };
    let base = mock_server(
        Router::new()
            .route(REWARDS, rewards)
            .route(REDEMPTIONS, patch(record)),
    )
    .await?;
    write_json(&tw.path(), &json!({"access_token":"test"}))?;
    tw.state.lock().api = Some(Arc::new(Api::mock(tw.path(), base)?));
    tw.command(&json!({"cmd":"tw_create","title":"  Заказ  музыки ","cost":300}))
        .await?;
    assert_eq!(tw.state()["rewards"][0]["title"], "Заказ музыки");
    assert!(
        tw.command(&json!({"cmd":"tw_delete","rid":"foreign"}))
            .await
            .is_err()
    );
    tw.command(&json!({"cmd":"tw_toggle","rid":"own","enabled":false}))
        .await?;
    assert_eq!(tw.state()["rewards"][0]["enabled"], false);
    tw.command(&json!({"cmd":"tw_refresh"})).await?;
    assert_eq!(tw.ids(), ["own"]);
    assert_eq!(tw.state()["rewards"].as_array().unwrap().len(), 1);
    assert!(
        tw.redeem(&json!({"id":"ignored","reward":{"id":"foreign"}}))
            .is_none()
    );
    for id in ["played", "refused", "pending"] {
        let event =
            json!({"id":id,"user_login":"viewer","user_input":"song","reward":{"id":"own"}});
        assert_eq!(tw.redeem(&event), Some((id.into(), "song".into(), None)));
        assert!(tw.redeem(&event).is_none());
    }
    tw.answer("played", true);
    tw.answer("played", false);
    tw.answer("refused", false);
    let deletion = tw.command(&json!({"cmd":"tw_delete","rid":"own"})).await;
    assert!(deletion.unwrap_err().to_string().contains("дождитесь"));
    tw.shutdown().await;
    tw.answer("pending", true);
    let mut recorded = answers.lock();
    recorded.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        *recorded,
        vec![
            ("pending".into(), json!("CANCELED")),
            ("played".into(), json!("FULFILLED")),
            ("refused".into(), json!("CANCELED"))
        ]
    );
    Ok(())
}

pub(super) async fn mock_twitch(
    dir: &std::path::Path,
    routes: Router,
) -> Result<(Twitch, Arc<Api>)> {
    let tw = crate::App::new(dir).0.twitch;
    tw.state.lock().rewards.push(json!({"id":"mine"}));
    write_json(&tw.path(), &json!({"access_token":"fake"}))?;
    let mut api = Api::mock(tw.path(), mock_server(routes).await?)?;
    api.bid = "account".into();
    let api = Arc::new(api);
    tw.state.lock().api = Some(api.clone());
    Ok((tw, api))
}

#[tokio::test]
async fn failed_refund_stays_pending_until_twitch_acknowledges() -> Result<()> {
    let dir = tempfile::tempdir()?;
    write_json(
        &dir.path().join("history.json"),
        &json!([
            {"status":"pending","decision":"refund","oid":"x","id":1}
        ]),
    )?;
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = attempts.clone();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let routes = Router::new().route(
        REDEMPTIONS,
        patch(move |Json(body): Json<Value>| {
            let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tx.send(body["status"].clone()).unwrap();
            async move {
                if n == 0 {
                    (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})))
                } else {
                    (
                        StatusCode::OK,
                        Json(json!({"data":[{"id":"x","status":"CANCELED"}]})),
                    )
                }
            }
        }),
    );
    let (tw, api) = mock_twitch(dir.path(), routes).await?;
    assert!(tw.reserve("x", "mine"));
    tw.answer("x", false);
    let send = tw.drain_answers(&api);
    tokio::pin!(send);
    tokio::select! {
        _=&mut send=>panic!("a failed PATCH was marked as confirmed"),
        received=rx.recv()=>assert_eq!(received, Some(json!("CANCELED"))),
    }
    assert!(tw.state.lock().pending.contains_key("x"));
    assert_eq!(tw.engine.lock().history()["items"][0]["status"], "pending");
    timeout(Duration::from_secs(4), send).await?;
    assert_eq!(rx.try_recv()?, json!("CANCELED"));
    assert!(tw.state.lock().pending.is_empty());
    assert_eq!(tw.engine.lock().history()["items"][0]["status"], "refund");
    Ok(())
}

#[tokio::test]
async fn restores_unconfirmed_play_and_reconciles_lost_acknowledgement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    write_json(
        &dir.path().join("history.json"),
        &json!([
            {"id":1,"status":"pending","decision":"played","oid":"played"},
            {"id":2,"status":"pending","decision":"refund","oid":"canceled"},
            {"id":3,"status":"pending","decision":"refund","oid":"unknown"}
        ]),
    )?;
    let routes = Router::new().route(
        REDEMPTIONS,
        get(|Query(q): Query<HashMap<String, String>>| async move {
            if q.contains_key("status") {
                Json(json!({"data":[{"id":"played"},{"id":"offline"}]}))
            } else {
                Json(json!({"data":[{"id":"canceled","status":"CANCELED"}]}))
            }
        })
        .patch(
            |Query(q): Query<HashMap<String, String>>, Json(body): Json<Value>| async move {
                let id = &q["id"];
                let expected = if id == "played" {
                    "FULFILLED"
                } else {
                    "CANCELED"
                };
                assert_eq!(body["status"], expected);
                Json(json!({"data":[{"id":id,"status":expected}]}))
            },
        ),
    );
    let (tw, api) = mock_twitch(dir.path(), routes).await?;
    tw.restore(&api).await?;
    assert_eq!(tw.state.lock().pending.len(), 2);
    let saved = read_json(&dir.path().join("history.json"), Value::Null);
    assert_eq!(saved[3]["oid"], "offline");
    assert_eq!(saved[3]["broadcaster_id"], "account");
    assert_eq!(saved[3]["reward_id"], "mine");
    tw.drain_answers(&api).await;
    assert!(tw.state.lock().pending.is_empty());
    let saved = read_json(&dir.path().join("history.json"), Value::Null);
    assert_eq!(saved[0]["status"], "played");
    assert_eq!(saved[1]["status"], "refund");
    assert_eq!(saved[2]["status"], "pending");
    Ok(())
}

#[tokio::test]
async fn missed_purchases_are_ordered_once_and_backlog_is_bounded() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let routes = Router::new().route(
        REDEMPTIONS,
        get(|Query(q): Query<HashMap<String, String>>| async move {
            let reward = &q["reward_id"];
            let (id, stamp) = if reward == "mine" {
                ("second", "2026-03-01T10:00:00.100Z")
            } else {
                ("first", "2026-03-01T10:00:00Z")
            };
            Json(json!({"data":[{"id":id,"redeemed_at":stamp,"reward":{"id":reward}}]}))
        }),
    );
    let (tw, api) = mock_twitch(dir.path(), routes).await?;
    tw.state.lock().rewards.push(json!({"id":"another"}));
    let (tx, mut rx) = tokio::sync::mpsc::channel(10);
    let mut inbox = eventsub::Inbox::new(&tx);
    inbox.merge(&tw, tw.scan(&api).await.0);
    inbox.merge(&tw, tw.scan(&api).await.0);
    assert_eq!(rx.try_recv()?.0, "first");
    assert_eq!(rx.try_recv()?.0, "second");
    assert!(rx.try_recv().is_err());
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let (tw,api)=mock_twitch(dir.path(), Router::new().route(REDEMPTIONS,get(||async{
       Json(json!({"data":[{"id":"ok","reward":{"id":"mine"}},{"id":"extra","reward":{"id":"mine"}}]}))
    }))).await?;
    eventsub::Inbox::new(&tx).merge(&tw, tw.scan(&api).await.0);
    assert_eq!(rx.try_recv()?.0, "ok");
    assert_eq!(tw.state.lock().pending["extra"].answer, Some(false));
    Ok(())
}

#[tokio::test]
async fn protects_reward_when_purchase_only_exists_on_twitch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let routes = Router::new()
        .route(
            REWARDS,
            patch(move |Json(d): Json<Value>| async move {
                tx.send(d["is_enabled"].clone()).unwrap();
                Json(json!({}))
            })
            .delete(|| async { StatusCode::NO_CONTENT }),
        )
        .route(
            REDEMPTIONS,
            get(|| async { Json(json!({"data":[{"id":"unseen"}]})) }),
        );
    let (tw, _) = mock_twitch(dir.path(), routes).await?;
    let error = tw
        .command(&json!({"cmd":"tw_delete","rid":"mine"}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("дождитесь"));
    assert_eq!(rx.try_recv()?, false);
    assert_eq!(rx.try_recv()?, true);
    assert_eq!(tw.ids(), ["mine"]);
    Ok(())
}

#[tokio::test]
async fn revoked_access_is_distinct_from_a_network_failure() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for (status, temporary) in [
        (StatusCode::UNAUTHORIZED, false),
        (StatusCode::SERVICE_UNAVAILABLE, true),
    ] {
        let routes = Router::new().route("/validate", get(move || async move { status }));
        let (_, api) = mock_twitch(dir.path(), routes).await?;
        let result = api.revalidate().await;
        if temporary {
            assert!(result.is_err());
        } else {
            assert!(!result?);
        }
    }
    Ok(())
}

#[tokio::test]
async fn lost_patch_response_is_reconciled_by_id() -> Result<()> {
    for status in [StatusCode::BAD_REQUEST, StatusCode::NOT_FOUND] {
        let dir = tempfile::tempdir()?;
        let routes = Router::new().route(
            REDEMPTIONS,
            patch(move || async move { status }).get(
                |Query(q): Query<HashMap<String, String>>| async move {
                    assert_eq!(q["id"], "done");
                    assert_eq!(q["reward_id"], "mine");
                    Json(json!({"data":[{"id":"done","status":"FULFILLED"}]}))
                },
            ),
        );
        let (tw, api) = mock_twitch(dir.path(), routes).await?;
        assert!(tw.reserve("done", "mine"));
        tw.answer("done", true);
        timeout(Duration::from_secs(2), tw.drain_answers(&api)).await?;
        assert!(tw.state.lock().pending.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn switching_channels_preserves_other_reward_ids() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let routes = Router::new().route(
        REWARDS,
        get(|Query(q): Query<HashMap<String, String>>| async move {
            Json(json!({"data":[{"id":q["broadcaster_id"]},{"id":"untracked"}]}))
        }),
    );
    let (tw, mut api) = mock_twitch(dir.path(), routes).await?;
    tw.save_ids(vec!["first".into(), "second".into()])?;
    tw.state.lock().api = None;
    let api = Arc::get_mut(&mut api).unwrap();
    for bid in ["first", "second", "first"] {
        api.bid = bid.into();
        tw.refresh(api).await?;
        assert_eq!(tw.ids(), [bid]);
        assert_eq!(tw.known_ids(), ["first", "second"]);
    }
    Ok(())
}
