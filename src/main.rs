#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audio;
mod engine;
mod media;
mod music;
mod server;
mod store;
#[cfg(windows)]
mod tray;
mod twitch;

use anyhow::Result;
use parking_lot::Mutex;
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, sync::mpsc};

type Shared = Arc<Mutex<engine::Engine>>;
type Replies = mpsc::UnboundedReceiver<(String, bool)>;

#[derive(Clone)]
struct App {
    inner: Shared,
    twitch: twitch::Twitch,
}

impl App {
    fn new(dir: &Path) -> (Self, Replies) {
        let (tx, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Mutex::new(engine::Engine::new(dir, tx)));
        let twitch = twitch::Twitch::new(inner.clone());
        (Self { inner, twitch }, rx)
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

async fn start(dir: &Path) -> Result<()> {
    let (app, mut answers) = App::new(dir);
    let port = app.inner.lock().s["port"].as_u64().unwrap_or(8735) as u16;
    let base = format!("http://127.0.0.1:{port}");
    let listener = match TcpListener::bind(("127.0.0.1", port)).await {
        Ok(listener) => listener,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            open_url(&format!("{base}/panel"));
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    let router = server::router(app.clone());
    let http = tokio::spawn(async move { axum::serve(listener, router).await });
    let worker = tokio::spawn(engine::run(app.inner.clone()));
    app.twitch.start();
    let token = store::read_json(&dir.join("player_token.json"), serde_json::Value::Null);
    let first = music::string(&token, "access_token").is_empty();
    let panel = first || std::env::args().any(|x| x == "--panel");
    if panel {
        open_url(&format!("{base}/panel{}", if first { "#tw" } else { "" }));
    }

    #[cfg(windows)]
    let quit = async { tokio::task::spawn_blocking(move || tray::run(&base, !panel)).await? };
    #[cfg(not(windows))]
    let quit = async { Ok::<_, anyhow::Error>(tokio::signal::ctrl_c().await?) };
    tokio::pin!(quit);
    let outcome = loop {
        tokio::select! {
            result=&mut quit=>break result,
            Some((oid,ok))=answers.recv()=>app.twitch.answer(&oid,ok),
        }
    };
    http.abort();
    worker.abort();
    let _ = worker.await;
    while let Ok((oid, ok)) = answers.try_recv() {
        app.twitch.answer(&oid, ok);
    }
    app.twitch.shutdown().await;
    let mut engine = app.inner.lock();
    engine.lib.retry_save();
    engine.save_settings();
    outcome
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
    let result = start(&dir).await;
    if let Err(e) = &result {
        log(format!("{e:#}"));
    }
    result
}
