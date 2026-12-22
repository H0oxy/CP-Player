use super::*;
use crate::{App, donations::Payment};
use serde_json::json;

fn pay(id: u64) -> Value {
    json!({"id":id,"type":"donation","vars":{"name":"Alex",
        "sum":"2.50","currency":"EUR","comment":"!трек Song"}})
}

fn tello(id: &str) -> Value {
    json!({"pubId":id,"isPublished":true,"clientName":"Lesia",
        "amount":125,"currency":"UAH","message":"!трек Song"})
}

fn sink(app: &App, provider: &'static str) -> Sink {
    app.inner.lock().s["donation_rules"] = json!({"enabled":true,"priority":true,
        "mode":"link_or_command","command":"!трек","ranges":[
            {"currency":"EUR","min":"2.50","max":""},{"currency":"UAH","min":"100","max":"150"}]});
    Sink {
        hub: app.donations.clone(),
        provider,
    }
}

#[test]
fn widget_wakes_only_the_owners_donatello_reader_and_never_appears_in_settings() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let hub = &app.donations;
    let connect = |provider: &str, token: &str| {
        hub.configure(&json!({"action":"connect","provider":provider,"token":token}))
    };
    let url = "https://donatello.to/widget/abc123/token/fixture-key_0123";
    assert_eq!(widget_key(url), Some("fixture-key_0123"));
    for bad in [
        "https://donatello.to.invalid/widget/abc/token/fixture-key",
        "https://donatello.to/widget/../token/fixture-key",
        "https://donatello.to/widget/a/token/fixture-key?other",
        "https://donatello.to/widget/a/token/fixture-key/info",
        "http://donatello.to/widget/a/token/fixture-key",
    ] {
        assert!(connect("donatello", bad).is_err());
    }
    assert!(connect("donatepay_ru", url).is_err());
    connect("donatello", url).unwrap();
    assert!(!hub.summary().to_string().contains("fixture-key"));
    assert!(!app.inner.lock().s.to_string().contains("fixture-key"));
    hub.configure(&json!({"action":"disconnect","provider":"donatello"}))
        .unwrap();
}

#[test]
fn donatello_recovers_more_than_a_page_without_replaying_old_orders() {
    for count in [49usize, 50, 51] {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let sink = sink(&app, "donatello");
        let mut cursor = Cursor::Donatello(None);
        cursor
            .accept(&json!({"total":1,"content":[tello("old")]}), &sink)
            .unwrap();
        let mut rows = (1..=count)
            .rev()
            .map(|n| tello(&n.to_string()))
            .collect::<Vec<_>>();
        let Cursor::Donatello(Some(page)) = &cursor else {
            panic!()
        };
        assert_eq!(
            page.older_pages(
                &json!({"total":count+1,"content":rows.iter().take(50).collect::<Vec<_>>()})
            ),
            u64::from(count > 50)
        );
        rows.push(tello("old"));
        if count > 50 {
            cursor.accept(&json!({"first":false,"page":1,"total":count+1-50,"content":rows[50..].to_vec()}),&sink).unwrap();
        }
        let latest = json!({"total":count+1,"content":rows[..50].to_vec()});
        cursor.accept(&latest, &sink).unwrap();
        cursor.accept(&latest, &sink).unwrap();
        let receipts: Value =
            serde_json::from_slice(&std::fs::read(&app.donations.path).unwrap()).unwrap();
        assert_eq!(receipts.as_array().unwrap().len(), count);
        assert_eq!(receipts[0], "donatello/1");
        assert_eq!(receipts[count - 1], format!("donatello/{count}"));
    }
}

#[tokio::test]
async fn socket_wakes_an_idle_reader_and_rechecks_late_payments_once() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let feed = sink(&app, "donatello");
    let mut orders = app.donations.rx.lock().take().unwrap();
    let mut cursor = Cursor::Donatello(None);
    let before = json!({"content":[tello("old")]});
    let after = json!({"content":[tello("paid"),tello("old")]});
    cursor.accept(&before, &feed).unwrap();
    use axum::{Json, Router, routing::get};
    let server = Router::new()
        .route("/before", get(move || async move { Json(before) }))
        .route("/after", get(move || async move { Json(after) }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
    let client = Client::builder().no_proxy().build().unwrap();
    let (tx, mut rx) = tokio::sync::watch::channel(Signal::Live);
    let calls = std::cell::Cell::new(0);
    let reader = read_feed(&client, &feed, None, cursor, &mut rx, |page| {
        assert_eq!(page, 0);
        calls.set(calls.get() + 1);
        let path = if calls.get() == 1 { "before" } else { "after" };
        client.get(format!("http://{addr}/{path}"))
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            _ = reader => panic!("unexpected disconnect"),
            _ = async {
                tokio::task::yield_now().await;
                assert_eq!(calls.get(), 0);
                tx.send_replace(Signal::Alert);
                while calls.get() == 0 { tokio::task::yield_now().await; }
                assert!(orders.try_recv().is_err());
                assert_eq!(orders.recv().await.unwrap().label, "Donatello · 125 UAH");
                assert_eq!(calls.get(), 2);
                for _ in 0..10 { tx.send_replace(Signal::Alert); }
                while calls.get() == 2 { tokio::time::sleep(Duration::from_millis(10)).await; }
                tokio::time::sleep(Duration::from_millis(100)).await;
                assert_eq!(calls.get(), 3);
                assert!(orders.try_recv().is_err());
            } => {}
        }
    })
    .await
    .unwrap();
    task.abort();
}

#[test]
fn providers_keep_separate_keys_and_never_publish_them() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    for name in ["donatepay_ru", "donatepay_eu", "donatello"] {
        let token = format!("fixture-{name}");
        let hub = &app.donations;
        assert_eq!(hub.summary()["sources"][name]["status"], "off");
        hub.configure(&json!({"action":"connect","provider":name,"token":token}))
            .unwrap();
        let state = hub.summary();
        assert_eq!(state["sources"][name]["status"], "paused");
        assert!(!state.to_string().contains(&token));
        assert!(!app.inner.lock().s.to_string().contains(&token));
    }
    let (restored, _) = App::new(dir.path());
    let hub = &restored.donations;
    for name in ["donatepay_ru", "donatepay_eu", "donatello"] {
        assert_eq!(
            hub.links[name].key.borrow().as_ref().unwrap(),
            &format!("fixture-{name}")
        );
        hub.configure(&json!({"action":"disconnect","provider":name}))
            .unwrap();
        assert_eq!(hub.summary()["sources"][name]["saved"], false);
    }
}

#[test]
fn ids_and_amounts_are_provider_specific_and_history_is_never_imported() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let dp = sink(&app, "donatepay_eu");
    let dt = sink(&app, "donatello");
    let mut donations = app.donations.rx.lock().take().unwrap();
    let mut a = Cursor::DonatePay(None);
    let mut b = Cursor::Donatello(None);
    let old = json!({"status":"success","data":[pay(10)]});
    let previous = json!({"success":true,"total":2,"content":[tello("old"),tello("older")]});
    a.accept(&old, &dp).unwrap();
    b.accept(&previous, &dt).unwrap();
    assert_eq!(
        b.accept(&json!({"success":true,"content":[]}), &dt),
        Err(Failure::Retry)
    );
    b.accept(&previous, &dt).unwrap();
    assert!(donations.try_recv().is_err());
    assert!(!app.donations.path.exists());

    let mut low = pay(11);
    low["vars"]["sum"] = json!("2.49");
    let mut hidden = tello("private");
    hidden["isPublished"] = json!(false);
    let mut too_much = tello("expensive");
    too_much["amount"] = json!("150.01");
    let added = json!({"status":"success","data":[pay(12),low,pay(10)]});
    let recent = json!({"success":true,"total":6,"content":[tello("z"),hidden,too_much,tello("12"),tello("old")]});
    assert_eq!(
        a.accept(&json!({"status":"error","message":"Incorrect token"}), &dp),
        Err(Failure::Key)
    );
    assert_eq!(
        b.accept(&json!({"success":false,"content":[]}), &dt),
        Err(Failure::Retry)
    );
    for _ in 0..2 {
        a.accept(&added, &dp).unwrap();
        b.accept(&recent, &dt).unwrap();
    }
    for (label, user) in [
        ("DonatePay · 2.50 EUR", "Alex"),
        ("Donatello · 125 UAH", "Lesia"),
        ("Donatello · 125 UAH", "Lesia"),
    ] {
        let item = donations.try_recv().unwrap();
        assert_eq!(item.label, label);
        assert_eq!(item.user, user);
        assert_eq!(item.query, "Song");
        assert!(!item.test);
    }
    assert!(donations.try_recv().is_err());
    let receipts: Value =
        serde_json::from_slice(&std::fs::read(&app.donations.path).unwrap()).unwrap();
    assert_eq!(
        receipts,
        json!([
            "donatepay_eu/notification:12",
            "donatello/12",
            "donatello/z"
        ])
    );
    // Removing the head can reveal older records at the end of the page.
    b.accept(
        &json!({"total":5,"content":[tello("12"),tello("old"),tello("ancient")]}),
        &dt,
    )
    .unwrap();
    assert!(donations.try_recv().is_err());
}

#[test]
fn empty_feeds_and_blocked_storage_recover_without_losing_the_first_request() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("donation-receipts.json");
    std::fs::write(&file, "broken").unwrap();
    let (app, _) = App::new(dir.path());
    let mut donations = app.donations.rx.lock().take().unwrap();
    for (name, mut cursor, baseline, first) in [
        (
            "donatepay_eu",
            Cursor::DonatePay(None),
            json!({"status":"success","data":[]}),
            json!({"status":"success","data":[pay(1)]}),
        ),
        (
            "donatello",
            Cursor::Donatello(None),
            json!({"success":true,"content":[]}),
            json!({"success":true,"content":[tello("1")]}),
        ),
    ] {
        let target = sink(&app, name);
        cursor.accept(&baseline, &target).unwrap();
        *app.donations.receipts.lock() = None;
        std::fs::write(&file, "broken").unwrap();
        let _ = cursor.accept(&first, &target);
        assert!(donations.try_recv().is_err());
        std::fs::write(&file, "[]").unwrap();
        cursor.accept(&first, &target).unwrap();
        assert_eq!(donations.try_recv().unwrap().query, "Song");
    }
}

#[test]
fn tests_replays_unpublished_and_unsuccessful_payments_are_ignored() {
    for (provider, row, fields) in [
        (
            "donatepay_eu",
            pay(1),
            vec![
                ("type", json!("cashout")),
                ("status", json!("wait")),
                ("status", json!("user")),
                ("status", json!("cancel")),
                ("id", json!(0)),
            ],
        ),
        (
            "donatello",
            tello("one"),
            vec![
                ("isPublished", json!(false)),
                ("isPublished", Value::Null),
                ("isSubscription", json!(true)),
                ("pubId", Value::Null),
                ("ban", json!(true)),
            ],
        ),
    ] {
        for (field, value) in fields.into_iter().chain([
            ("isTest", json!(true)),
            ("is_replay", json!(1)),
            ("currency", Value::Null),
        ]) {
            let mut item = row.clone();
            if provider == "donatepay_eu" && field == "currency" {
                item["vars"][field] = value;
            } else {
                item[field] = value;
            }
            assert!(
                Payment::read(provider, &item).is_none(),
                "{provider} {field}"
            );
        }
    }
}

#[tokio::test]
async fn both_feeds_send_requests_through_the_viewer_queue_and_hide_amounts_in_obs() {
    for (provider, mut cursor, baseline, rows, user, label) in [
        (
            "donatepay_eu",
            Cursor::DonatePay(None),
            json!({"status":"success","data":[pay(10)]}),
            json!({"status":"success","data":[pay(11)]}),
            "Alex",
            "DonatePay · 2.50 EUR",
        ),
        (
            "donatello",
            Cursor::Donatello(None),
            json!({"success":true,"content":[tello("old")]}),
            json!({"success":true,"content":[tello("next"),tello("old")]}),
            "Lesia",
            "Donatello · 125 UAH",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (app, mut replies) = App::new(dir.path());
        crate::donations::tests::seed_song(&app);
        let feed = sink(&app, provider);
        let worker = app.donations.start();
        cursor.accept(&baseline, &feed).unwrap();
        cursor.accept(&rows, &feed).unwrap();
        cursor.accept(&rows, &feed).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !app.donations.last.lock().contains("Трек в очереди") {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        {
            let mut engine = app.inner.lock();
            let state = engine.snapshot();
            let queue = state["queue"].as_array().unwrap();
            assert_eq!(queue.len(), 2);
            assert_eq!(queue[0]["kind"], "donation");
            assert_eq!(queue[1]["kind"], "order");
            let instance = engine.instance;
            engine.command(&json!({"cmd":"play_now","instance":instance,"eid":queue[0]["eid"]}));
            let widget = engine.widget_snapshot();
            assert_eq!(widget["now"]["user"], user);
            assert_eq!(widget["now"]["kind"], "order");
            assert!(!widget.to_string().contains("EUR"));
            assert!(!widget.to_string().contains("UAH"));
            engine.command(&json!({"cmd":"skip","instance":instance,"eid":widget["now"]["eid"]}));
            assert_eq!(engine.history()["items"][0]["donation"], label);
        }
        app.donations.shutdown(worker).await.unwrap();
        assert!(replies.try_recv().is_err());
    }
}

#[tokio::test]
async fn read_only_requests_use_separate_auth_and_handle_rate_limits_and_bad_responses() {
    use axum::{Json, Router, routing::get};
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let key = "fixture+with&special=chars";
    for (after, order) in [(None, "DESC"), (Some(91), "ASC")] {
        let req = Cursor::DonatePay(after)
            .request(&client, key, "donatepay_eu")
            .build()
            .unwrap();
        assert_eq!(req.url().host_str(), Some("donatepay.eu"));
        assert_eq!(req.url().path(), "/api/v1/notifications");
        let params = req
            .url()
            .query_pairs()
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(params["order"], order);
        assert_eq!(params["type"], "donation");
        assert_eq!(params["access_token"], key);
        assert_eq!(params.get("after").map(|v| v.as_ref()), after.map(|_| "91"));
        assert!(req.headers().get("X-Token").is_none());
    }
    let req = Cursor::Donatello(None)
        .request(&client, key, "donatello")
        .build()
        .unwrap();
    assert_eq!(
        req.url().as_str(),
        "https://donatello.to/api/v1/donates?page=0&size=50"
    );
    assert_eq!(req.headers()["X-Token"], key);
    let server = Router::new()
        .route(
            "/ok",
            get(|| async { Json(json!({"success":true,"content":[]})) }),
        )
        .route(
            "/widget/info",
            get(|| async {
                Json(json!({"amount":125,"currency":"UAH","message":"!трек Song"}))
            }),
        )
        .route(
            "/bad",
            get(|| async { (StatusCode::UNAUTHORIZED, "private error") }),
        )
        .route(
            "/limit",
            get(|| async { (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "81")]) }),
        )
        .route(
            "/redirect",
            get(|| async { axum::response::Redirect::temporary("/ok") }),
        )
        .route("/large", get(|| async { " ".repeat(MAX_BYTES + 1) + "{}" }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(socket, server).await.unwrap() });
    let get = |path: &str| client.get(format!("http://{addr}/{path}"));
    assert_eq!(fetch(get("ok")).await.unwrap()["success"], true);
    let widget = format!("http://{addr}/widget");
    let mut previous = Value::Null;
    tokio::time::timeout(
        Duration::from_secs(2),
        wait_for_alert(&client, &widget, &mut previous),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        tokio::time::timeout(
            Duration::from_millis(100),
            wait_for_alert(&client, &widget, &mut previous)
        )
        .await
        .is_err()
    );
    assert_eq!(fetch(get("bad")).await, Err(Failure::Key));
    assert_eq!(fetch(get("limit")).await, Err(Failure::Limited(81)));
    assert_eq!(fetch(get("redirect")).await, Err(Failure::Retry));
    assert_eq!(fetch(get("large")).await, Err(Failure::Retry));
    task.abort();
}
