use super::*;
use futures_util::StreamExt;
use serde_json::json;
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;

const ID: &str = "0123456789abcdef01234567";
const OTHER: &str = "76543210fedcba9876543210";

#[test]
fn identify_only_unambiguous_owner_fields_on_the_donatello_origin() {
    let widget = format!("<script>const userId = '{ID}'; const widgetId = 'abc';</script>");
    assert_eq!(widget_owner(&widget, "abc").as_deref(), Some(ID));
    assert_eq!(widget_owner(&widget, "xyz"), None);
    assert_eq!(widget_owner("let userId='short';", "abc"), None);
    assert_eq!(
        widget_owner(&format!("{widget}\nvar userId='{OTHER}'"), "abc"),
        None
    );
    assert_eq!(
        profile_url("https://donatello.to/a-b_1/").as_deref(),
        Some("https://donatello.to/a-b_1")
    );
    for page in [
        "https://donatello.to.example/u",
        "https://donatello.to/..",
        "https://donatello.to/a/b",
        "https://donatello.to/a?b",
        "http://donatello.to/u",
    ] {
        assert_eq!(profile_url(page), None);
    }
    let profile = |author| {
        format!(
            "UserPage.init({{\n tiers: [{}],\n posts: [{}],\n}});</script>",
            json!({"userId":ID}),
            json!({"authorId":author,"comments":[{"userId":OTHER}]})
        )
    };
    assert_eq!(page_owner(&profile(ID)).as_deref(), Some(ID));
    assert_eq!(page_owner(&profile(OTHER)), None);
    assert_eq!(
        page_owner("UserPage.init({\n tiers: [],\n posts: [],\n});"),
        None
    );
    assert_eq!(page_owner(&widget), None);
}

#[test]
fn only_owner_donation_events_can_wake_the_reader() {
    let event = |name, data| format!("42{}", json!([name, data]));
    let ok = json!({"userId":ID,"amount":125});
    assert!(own_alert(&event(ID, ok.clone()), ID));
    assert!(!own_alert(&event(OTHER, ok), ID));
    for data in [
        json!({"userId":OTHER,"amount":125}),
        json!({"userId":ID}),
        json!({"userId":ID,"amount":125,"isDecrement":true}),
        json!({"widgetId":ID,"amount":125}),
    ] {
        assert!(!own_alert(&event(ID, data), ID));
    }
    assert!(!own_alert("42[", ID));
}

#[tokio::test]
async fn socket_connects_answers_heartbeats_filters_channels_and_reports_disconnect() {
    timeout(Duration::from_secs(4), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "ws://{}/socket.io/?EIO=4&transport=websocket&userId={ID}",
            listener.local_addr().unwrap()
        );
        let (tx, mut rx) = watch::channel(Signal::Connecting);
        let task = tokio::spawn(async move { session(&url, ID, &tx).await });
        let mut ws = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        ws.send(Message::text(
            r#"0{"sid":"s","pingInterval":25000,"pingTimeout":20000}"#,
        ))
        .await
        .unwrap();
        assert_eq!(ws.next().await.unwrap().unwrap().to_text().unwrap(), "40");
        ws.send(Message::text(r#"40{"sid":"ok"}"#)).await.unwrap();
        rx.changed().await.unwrap();
        assert_eq!(*rx.borrow(), Signal::Live);
        let event =
            |name| Message::text(format!("42{}", json!([name,{"userId":name,"amount":125}])));
        ws.send(event(OTHER)).await.unwrap();
        ws.send(Message::text("2")).await.unwrap();
        assert_eq!(ws.next().await.unwrap().unwrap().to_text().unwrap(), "3");
        assert!(!rx.has_changed().unwrap());
        for _ in 0..2 {
            ws.send(event(ID)).await.unwrap();
            rx.changed().await.unwrap();
            assert_eq!(*rx.borrow(), Signal::Alert);
        }
        ws.send(Message::text("41")).await.unwrap();
        assert!(task.await.unwrap().is_err());
    })
    .await
    .unwrap();
}
