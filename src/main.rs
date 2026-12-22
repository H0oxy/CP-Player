#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audio;
mod bridge;
mod donations;
mod engine;
mod i18n;
mod media;
mod music;
mod obs;
mod server;
mod store;
#[cfg(windows)]
mod tray;
mod twitch;
mod vault;

use anyhow::Result;
use parking_lot::Mutex;
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, sync::mpsc};

type Shared = Arc<Mutex<engine::Engine>>;
type Replies = mpsc::UnboundedReceiver<(String, bool)>;

#[derive(Clone)]
struct App {
    inner: Shared,
    twitch: twitch::Twitch,
    donations: Arc<donations::Hub>,
}

impl App {
    #[cfg(test)]
    fn new(dir: &Path) -> (Self, Replies) {
        Self::try_new(dir).unwrap()
    }

    #[cfg(test)]
    fn try_new(dir: &Path) -> Result<(Self, Replies)> {
        Ok(Self::with_settings(dir, store::try_settings(dir)?))
    }

    fn with_settings(dir: &Path, settings: serde_json::Value) -> (Self, Replies) {
        i18n::activate(&settings);
        let (tx, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Mutex::new(engine::Engine::new(dir, tx, settings)));
        let twitch = twitch::Twitch::new(inner.clone());
        let donations = donations::Hub::new(inner.clone());
        (
            Self {
                inner,
                twitch,
                donations,
            },
            rx,
        )
    }
}

static LOG: OnceLock<PathBuf> = OnceLock::new();
fn log(text: impl AsRef<str>) {
    if let Some(path) = LOG.get()
        && let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path)
    {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let _ = writeln!(file, "{now} {}", text.as_ref());
    }
    #[cfg(debug_assertions)]
    eprintln!("{}", text.as_ref());
}

fn open_url(url: &str) {
    #[cfg(windows)]
    {
        let u = url.to_owned();
        tokio::task::spawn_blocking(move || tray::open_url(&u));
    }
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

async fn running_player(base: &str) -> Result<bool> {
    let response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()?
        .get(format!("{base}/api/identity"))
        .send()
        .await?;
    // An earlier installation may still own the dock port during an upgrade.
    Ok(response.status().is_success()
        && matches!(response.content_length(), Some(4 | 9))
        && matches!(response.bytes().await?.as_ref(), b"Luma" | b"CP Player"))
}

#[cfg(test)]
#[tokio::test]
async fn occupied_port_must_identify_the_player() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = App::new(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    app.inner.lock().s["port"] = serde_json::json!(addr.port());
    let router = server::router(app);
    let run = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    assert!(running_player(&format!("http://{addr}")).await.unwrap());
    run.abort();

    let legacy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = legacy.local_addr().unwrap();
    let router = axum::Router::new().fallback(|| async { "CP Player" });
    let run = tokio::spawn(async move { axum::serve(legacy, router).await.unwrap() });
    assert!(running_player(&format!("http://{addr}")).await.unwrap());
    run.abort();

    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = other.local_addr().unwrap();
    let router = axum::Router::new().fallback(|| async { "Other app" });
    let run = tokio::spawn(async move { axum::serve(other, router).await.unwrap() });
    assert!(!running_player(&format!("http://{addr}")).await.unwrap());
    run.abort();
}

#[cfg(test)]
#[tokio::test]
async fn occupied_port_does_not_run_file_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = occupied.local_addr().unwrap().port();
    let server =
        tokio::spawn(async move { axum::serve(occupied, axum::Router::new()).await.unwrap() });
    let pending = dir.path().join("history.pending.json");
    std::fs::write(&pending, "[]").unwrap();
    store::write_json(
        &dir.path().join("player.json"),
        &serde_json::json!({"port":port}),
    )
    .unwrap();
    assert!(start(dir.path()).await.is_err());
    assert_eq!(std::fs::read_to_string(pending).unwrap(), "[]");
    for name in ["history.json", "playlists.json"] {
        assert!(!dir.path().join(name).exists());
    }
    server.abort();
}

async fn start(dir: &Path) -> Result<()> {
    let (settings, create) = store::read_settings(dir)?;
    i18n::activate(&settings);
    let port = settings["port"].as_u64().unwrap_or(8735) as u16;
    let base = format!("http://127.0.0.1:{port}");
    let listener = match TcpListener::bind(("127.0.0.1", port)).await {
        Ok(listener) => listener,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            anyhow::ensure!(
                running_player(&base).await.unwrap_or(false),
                crate::tr!(
                    "Порт {port} занят другой программой. Освободите его или измените port в player.json",
                    "Port {port} is in use. Free the port or change port in player.json."
                )
            );
            open_url(&format!("{base}/panel"));
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    // Recovery can replace history and playlist files. Only the listener
    // owner may run it. Keep the port reserved until the last shutdown write.
    let socket = listener.into_std()?;
    let listener = TcpListener::from_std(socket.try_clone()?)?;
    if create {
        store::ensure_settings(dir, &settings)?;
    }
    let (app, mut answers) = App::with_settings(dir, settings);
    let profiles = app.inner.lock().profiles.clone();
    let router = server::router(app.clone());
    let http = tokio::spawn(async move { axum::serve(listener, router).await });
    let canvas = tokio::spawn(obs::run(app.inner.clone()));
    let microphone = tokio::spawn(app.inner.lock().ducker().run());
    let worker = tokio::spawn(engine::run(app.inner.clone()));
    let refresh = tokio::spawn(engine::Engine::refresh_smart_mixes(app.inner.clone()));
    let first = !app.twitch.saved_login();
    app.twitch.start();
    let donations = app.donations.start();
    let panel = first || std::env::args().any(|x| x == "--panel");
    if panel {
        open_url(&format!("{base}/panel{}", if first { "#tw" } else { "" }));
    }

    #[cfg(windows)]
    let quit = async { tokio::task::spawn_blocking(move || tray::run(&base, !panel)).await? };
    #[cfg(not(windows))]
    let quit = async { Ok::<_, anyhow::Error>(tokio::signal::ctrl_c().await?) };
    tokio::pin!(quit);
    let mut retry = tokio::time::interval(Duration::from_secs(3));
    let positions = async {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            store::Library::flush_pending(&app.inner).await;
            engine::Engine::flush_airtime(&app.inner).await;
            profiles.flush(false).await;
        }
    };
    tokio::pin!(positions);
    let outcome = loop {
        tokio::select! {
            _=&mut positions=>unreachable!(),
            _=retry.tick()=>app.inner.lock().retry_history(),
            result=&mut quit=>break result,
            Some((oid,ok))=answers.recv()=>app.twitch.answer(&oid,ok),
        }
    };
    canvas.abort();
    microphone.abort();
    let _ = microphone.await;
    http.abort();
    refresh.abort();
    let _ = refresh.await;
    app.inner.lock().stop_harmonic();
    worker.abort();
    let _ = worker.await;
    profiles.shutdown().await;
    app.inner.lock().save_airtime_on_exit();
    let donation_result = app.donations.shutdown(donations).await;
    while let Ok((oid, ok)) = answers.try_recv() {
        app.twitch.answer(&oid, ok);
    }
    app.twitch.shutdown().await;
    let mut engine = app.inner.lock();
    engine.lib.flush_on_exit();
    engine.retry_history();
    engine.save_settings();
    drop(socket);
    outcome.and(donation_result)
}

#[tokio::main]
async fn main() -> Result<()> {
    let dir = if cfg!(debug_assertions) {
        std::env::current_dir()?
    } else {
        std::env::current_exe()?.parent().unwrap().to_path_buf()
    };
    let _ = LOG.set(dir.join("player.log"));
    std::panic::set_hook(Box::new(|p| log(p.to_string())));
    i18n::activate(&serde_json::Value::Null);
    let result = start(&dir).await;
    if let Err(e) = &result {
        log(format!("{e:#}"));
        #[cfg(all(windows, not(debug_assertions)))]
        {
            use windows_sys::{
                Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW},
                core::w,
            };
            let msg: Vec<u16> = format!("{e:#}\0").encode_utf16().collect();
            unsafe {
                MessageBoxW(std::ptr::null_mut(), msg.as_ptr(), w!("Luma"), MB_ICONERROR);
            }
        }
    }
    result
}
