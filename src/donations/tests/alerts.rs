use super::*;

const CHANNEL: &str = "$alerts:donation_1";

fn publication() -> Value {
    json!({"result":{"channel":CHANNEL,"data":{"seq":15,"data":{
        "id":120, "name":"Donations", "username":"Alice",
        "message_type":"text",
        "message":"https://www.youtube.com/watch?v=abcdef12345&list=RDabcdef12345&index=1",
        "amount":21, "currency":"RUB", "is_shown":1
    }}}})
}

#[tokio::test]
async fn live_youtube_mix_link_respects_the_minimum_and_queues_one_track() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    seed_song(&app);
    let hub = &app.donations;
    let sink = Sink {
        hub: hub.clone(),
        provider: "donationalerts",
    };
    let frame = publication();
    let data = alert(&frame, CHANNEL).expect("live donation publication");
    sink.event(data);
    assert!(hub.last.lock().contains("Сумма вне диапазона"));
    assert!(!hub.path.exists());

    app.inner.lock().s["donation_rules"]["ranges"][0]["min"] = json!("21");
    let worker = hub.start();
    sink.event(data);
    sink.event(data);
    timeout(Duration::from_secs(2), async {
        while !hub.last.lock().contains("Трек в очереди") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let state = app.inner.lock().snapshot();
    assert_eq!(state["queue"].as_array().unwrap().len(), 2);
    assert_eq!(state["queue"][0]["kind"], "donation");
    assert_eq!(state["queue"][0]["user"], "Alice");
    assert_eq!(state["queue"][0]["title"], "Song");
    assert_eq!(state["queue"][1]["kind"], "order");
    hub.shutdown(worker).await.unwrap();
}

#[test]
fn only_new_donations_on_the_subscribed_channel_are_eligible() {
    let read = |frame: &Value| Payment::read("donationalerts", alert(frame, CHANNEL)?);
    let mut frame = publication();
    assert!(alert(&frame, "$alerts:donation_2").is_none());
    frame["id"] = json!(2);
    assert!(read(&frame).is_none());
    for (field, value) in [
        ("name", json!("custom_alert")),
        ("name", Value::Null),
        ("id", json!(0)),
        ("is_test", json!(true)),
        ("is_replay", json!(1)),
        ("isPotentiallyUnsafe", json!(true)),
    ] {
        let mut frame = publication();
        frame["result"]["data"]["data"][field] = value;
        assert!(read(&frame).is_none(), "{field}");
    }
}
