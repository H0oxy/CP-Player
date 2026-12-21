use super::*;

fn submit(app: &App, id: &str) -> Result<Value> {
    let mut data = sample("125", "RUB", "!трек Song");
    data["id"] = json!(id);
    data["username"] = json!(id);
    app.donations
        .submit("local", Payment::read("local", &data).unwrap())
}

#[test]
fn inaccessible_history_does_not_consume_a_payment_id() {
    let dir = tempfile::tempdir().unwrap();
    let history = dir.path().join("history.json");
    std::fs::write(&history, "broken").unwrap();
    let (app, _) = App::new(dir.path());
    app.inner.lock().s["donation_rules"] = rules("command", "!трек");
    assert_eq!(app.donations.summary()["history_blocked"], true);
    assert!(submit(&app, "first").is_err());
    assert!(!app.donations.path.exists());
    assert_eq!(std::fs::read_to_string(&history).unwrap(), "broken");
    std::fs::write(history, "[]").unwrap();
    assert_eq!(submit(&app, "first").unwrap()["accepted"], true);
    assert_eq!(app.donations.summary()["history_blocked"], false);
    assert_eq!(submit(&app, "first").unwrap()["duplicate"], true);
}

#[test]
fn receipt_recovery_preserves_old_ids_and_resumes_intake_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("donation-receipts.json");
    std::fs::write(&file, "broken").unwrap();
    let (app, _) = App::new(dir.path());
    app.inner.lock().s["donation_rules"] = rules("command", "!трек");
    assert_eq!(app.donations.summary()["receipts_ready"], false);
    assert!(submit(&app, "new").is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "broken");
    std::fs::write(&file, r#"["local/previous"]"#).unwrap();
    assert_eq!(submit(&app, "previous").unwrap()["duplicate"], true);
    assert_eq!(app.donations.summary()["receipts_ready"], true);
    assert_eq!(submit(&app, "new").unwrap()["accepted"], true);
    assert_eq!(
        std::fs::read_to_string(&file)
            .unwrap()
            .matches("local/")
            .count(),
        2
    );
}

#[tokio::test]
async fn disabling_donations_during_handoff_records_the_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    app.inner.lock().s["donation_rules"] = rules("command", "!трек");
    assert_eq!(submit(&app, "first").unwrap()["accepted"], true);
    app.inner.lock().s["donation_rules"]["enabled"] = json!(false);
    let worker = app.donations.start();
    timeout(Duration::from_secs(2), async {
        while app.inner.lock().history()["items"][0]["status"] != "refused" {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    app.donations.shutdown(worker).await.unwrap();
    let (reopened, _) = App::new(dir.path());
    let history = reopened.inner.lock().history();
    assert_eq!(history["items"][0]["user"], "first");
    assert_eq!(history["items"][0]["status"], "refused");
}

#[tokio::test]
async fn shutdown_accounts_for_playing_queued_and_buffered_orders_exactly_once() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut replies) = App::new(dir.path());
    seed_song(&app);
    let hub = &app.donations;
    let worker = hub.start();
    for id in ["first", "second"] {
        assert_eq!(submit(&app, id).unwrap()["accepted"], true);
    }
    timeout(Duration::from_secs(2), async {
        while app.inner.lock().snapshot()["queue"]
            .as_array()
            .unwrap()
            .len()
            != 3
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    {
        let mut e = app.inner.lock();
        let eid = e.snapshot()["queue"][0]["eid"].clone();
        let instance = e.instance;
        e.command(&json!({"cmd":"play_now","instance":instance,"eid":eid}));
        assert_eq!(e.snapshot()["now"]["user"], "first");
    }
    assert_eq!(submit(&app, "buffered").unwrap()["accepted"], true);
    hub.shutdown(worker).await.unwrap();
    assert!(submit(&app, "late").is_err());
    assert!(replies.try_recv().is_err());
    let state = app.inner.lock().snapshot();
    assert_eq!(state["queue"].as_array().unwrap().len(), 1);
    assert_eq!(state["queue"][0]["kind"], "order");
    let (reopened, _) = App::new(dir.path());
    let history = reopened.inner.lock().history();
    let items = history["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    for id in ["first", "second", "buffered"] {
        let row = items.iter().find(|r| r["user"] == id).unwrap();
        assert_eq!(row["status"], "interrupted");
        assert_eq!(row["title"], "Song");
        assert_eq!(row["donation"], "Бот · 125 RUB");
        assert_eq!(submit(&reopened, id).unwrap()["duplicate"], true);
    }
    assert_eq!(submit(&reopened, "late").unwrap()["accepted"], true);
}
