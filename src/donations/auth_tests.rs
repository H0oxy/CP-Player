use super::*;
use crate::App;
use std::{sync::mpsc::sync_channel, thread};

#[test]
fn disconnect_waits_for_a_validated_donationalerts_callback() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let hub = &app.donations;
    let link = &hub.links["donationalerts"];
    *link.auth.lock() = Some(("once".into(), Instant::now()));
    let callback = json!({
        "provider":"donationalerts", "action":"callback", "state":"once", "token":"browser-key"
    });
    thread::scope(|scope| {
        // Pause the callback after the vault write, before it publishes the key.
        let pause = link.status.lock();
        let login = scope.spawn(|| hub.configure(&callback));
        let started = Instant::now();
        while credentials::read(&link.path).unwrap().is_none() {
            assert!(started.elapsed() < Duration::from_secs(3));
            thread::yield_now();
        }
        assert!(link.auth.try_lock().is_none());
        assert!(link.key.borrow().is_none());
        let (ready, waiting) = sync_channel(0);
        let disconnect = scope.spawn(move || {
            ready.send(()).unwrap();
            hub.configure(&json!({"provider":"donationalerts","action":"disconnect"}))
        });
        waiting.recv().unwrap();
        drop(pause);
        login.join().unwrap().unwrap();
        disconnect.join().unwrap().unwrap();
    });
    assert!(hub.configure(&callback).is_err());
    assert!(link.key.borrow().is_none());
    assert!(credentials::read(&link.path).unwrap().is_none());
    assert_eq!(hub.summary()["sources"]["donationalerts"]["status"], "off");
}
