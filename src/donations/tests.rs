use super::*;
use crate::donations::live::{Moderation, alert, dx_event};
use crate::{App, music};
use tokio::time::timeout;

fn rules(mode: &str, command: &str) -> Value {
    json!({"enabled":true,"priority":true,"mode":mode,"command":command,
        "ranges":[{"currency":"RUB","min":"100","max":"150.01"},{"currency":"USD","min":"1.99","max":""}]})
}
fn sample(amount: &str, code: &str, message: &str) -> Value {
    json!({"id":"one","currency":code,"amount":amount,"username":"Listener","message":message})
}

#[test]
fn amounts_commands_and_currency_bounds_are_independent() {
    let settings = json!({"music_sites":["youtube.com","youtu.be","soundcloud.com"]});
    let valid = |mode, cmd, value, code, text| {
        let payment = Payment::read("local", &sample(value, code, text)).unwrap();
        Rules::parse(&rules(mode, cmd))
            .unwrap()
            .select(&payment, &settings)
            .ok()
    };
    for (amount, currency, accept) in [
        ("99.9999", "RUB", false),
        ("100", "RUB", true),
        ("150.010", "RUB", true),
        ("150.0101", "RUB", false),
        ("1.99", "usd", true),
        ("1.98", "USD", false),
        ("99000", "USD", true),
        ("125", "EUR", false),
        ("-125", "RUB", false),
        ("1e3", "USD", false),
        ("0", "USD", false),
    ] {
        assert_eq!(
            valid("link_or_command", "!трек", amount, currency, "!ТРЕК Кино").is_some(),
            accept
        );
    }
    for (mode, command, msg, query) in [
        ("command", "!song", "!Song  My Song", Some("My Song")),
        ("command", "!song", "!songname Other", None),
        ("command", "!song", "https://youtu.be/abcdef12345", None),
        ("link_or_command", "!трек", "Привет", None),
        ("link_or_command", "", "Кино", Some("Кино")),
        ("link_or_command", "", "", None),
        (
            "link",
            "",
            "soundcloud.com/artist/song спасибо",
            Some("soundcloud.com/artist/song"),
        ),
        ("link", "", "vk.com/track", None),
        ("link", "", "Кино", None),
        ("message", "", "Спасибо", Some("Спасибо")),
        ("message", "", "    ", None),
    ] {
        assert_eq!(valid(mode, command, "100", "RUB", msg).as_deref(), query);
    }
    assert!(Rules::parse(&rules("command", "")).is_err());
    let mut invalid = rules("link", "");
    invalid["ranges"][1]["currency"] = json!("RUB");
    assert!(Rules::parse(&invalid).is_err());
    invalid["ranges"][1]["currency"] = json!("USD");
    invalid["ranges"][1]["max"] = json!("1");
    assert!(Rules::parse(&invalid).is_err());
}

#[test]
fn new_payments_only_and_native_moderation() {
    let da = json!({"result":{"channel":"$alerts:donation_1","data":{"data":{"data":{"id":120,"name":"donation","username":"Alice","amount":100,"currency":"RUB","message":"!трек Кино"}}}}});
    assert!(alert(&da, "$alerts:donation_2").is_none());
    let payment =
        Payment::read("donationalerts", alert(&da, "$alerts:donation_1").unwrap()).unwrap();
    assert_eq!(payment.id, "120");
    let mut dx = json!({"type":1,"target":"DonationCreated","arguments":[{"id":"123","amount":5.95,"amountInRub":500,"musicLink":"https://youtu.be/abcdef12345","currency":"USD","isTest":false}]});
    let payment = Payment::read("donatex", dx_event(&dx).unwrap()).unwrap();
    assert_eq!(payment.amount, "5.95");
    assert_eq!(
        Rules::parse(&rules("link", ""))
            .unwrap()
            .select(&payment, &json!({"music_sites":["youtu.be"]}))
            .unwrap(),
        "https://youtu.be/abcdef12345"
    );
    dx["arguments"][0]["isTest"] = json!(true);
    assert!(Payment::read("donatex", dx_event(&dx).unwrap()).is_none());
    dx["target"] = json!("DonationRerun");
    assert!(dx_event(&dx).is_none());
    let mut pending = Moderation::default();
    let mut dt = json!({"type":"donation.created","data":{"source":"DONATTY","id":"don_1","isTest":false,
       "amount":{"value":"105.00","currency":"RUB"},"moderation":{"status":"PENDING"},"donorName":"Alice","message":"!трек Кино"}});
    for status in ["BLOCKED", "PASSED"] {
        assert!(pending.approved(&dt).is_none());
        let approved=pending.approved(&json!({"type":"donation.moderated","data":{"id":"don_1","moderation":{"status":status}}})).unwrap();
        assert_eq!(
            Payment::read("donatty", &approved).is_some(),
            status == "PASSED"
        );
    }
    dt["data"]["source"] = json!("DONATION_ALERTS");
    assert!(pending.approved(&dt).is_none());
    dt["type"] = json!("donation.replayed");
    assert!(pending.approved(&dt).is_none());
}

#[tokio::test]
async fn authenticated_donation_reuses_checked_track_without_exposing_money_to_widget() {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut answers) = App::new(dir.path());
    let url = "https://www.youtube.com/watch?v=abcdef12345";
    let meta = json!({"title":"Song","url":url,"duration":30.0,"repeatable":true});
    {
        let mut e = app.inner.lock();
        e.s["donation_rules"] = rules("link_or_command", "!трек");
        e.save_settings();
        let track = music::Track {
            initial: None,
            secondary: None,
            checked: Instant::now(),
            meta: meta.clone(),
            site: "youtube.com".into(),
            audio: music::Stream {
                url: "https://cdn.test/audio".into(),
                headers: String::new(),
            },
            video: None,
            proxy: String::new(),
        };
        e.received("points", "Viewer", "Song");
        e.commit_order(
            "points".into(),
            "Song".into(),
            Ok((meta, Some(Arc::new(track)))),
        );
    }
    let token = "local-test-key-outside-of-settings-012345";
    let auth = format!("Bearer {token}");
    let d = sample("100.01", "RUB", "!трек Song");
    let hub = &app.donations;
    assert!(hub.local(&auth, &d).is_err());
    hub.configure(&json!({"action":"connect","provider":"local","token":token}))
        .unwrap();
    assert!(!hub.summary().to_string().contains(token));
    assert!(
        !std::fs::read_to_string(dir.path().join("player.json"))
            .unwrap()
            .contains(token)
    );
    assert!(hub.local("Bearer wrong", &d).is_err());
    hub.start();
    assert_eq!(hub.local(&auth, &d).unwrap()["accepted"], true);
    assert_eq!(hub.local(&auth, &d).unwrap()["duplicate"], true);
    timeout(Duration::from_secs(2), async {
        while app.inner.lock().snapshot()["queue"]
            .as_array()
            .unwrap()
            .len()
            != 2
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let (reopened, _) = App::new(dir.path());
    assert_eq!(
        reopened.donations.local(&auth, &d).unwrap()["duplicate"],
        true
    );
    {
        let mut e = app.inner.lock();
        let state = e.snapshot();
        assert_eq!(state["queue"][0]["kind"], "donation");
        assert_eq!(state["queue"][1]["kind"], "order");
        let instance = e.instance;
        e.command(&json!({"cmd":"play_now","instance":instance,"eid":state["queue"][0]["eid"]}));
        let widget = e.widget_snapshot();
        assert_eq!(widget["now"]["kind"], "order");
        assert_eq!(widget["now"]["user"], "Listener");
        assert!(!widget.to_string().contains("RUB"));
        let eid = e.snapshot()["now"]["eid"].clone();
        e.command(&json!({"cmd":"skip","instance":instance,"eid":eid}));
        assert_eq!(e.history()["items"][0]["donation"], "Бот · 100.01 RUB");
    }
    assert!(answers.try_recv().is_err());
    hub.configure(&json!({"action":"disconnect","provider":"local"}))
        .unwrap();
    assert!(hub.local(&auth, &d).is_err());
}
