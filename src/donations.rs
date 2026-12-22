//! Only host-selected, authenticated donation feeds can submit music requests.
#[cfg(test)]
mod auth_tests;
mod credentials;
mod donatello;
mod donatepay;
mod donatex;
mod live;
mod poll;
mod rules;
#[cfg(test)]
mod tests;
use rules::Payment;
pub use rules::Rules;

use crate::{Shared, engine, store};
use anyhow::{Context, Result, ensure};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};

fn services() -> [(&'static str, &'static str); 7] {
    [
        ("donationalerts", "DonationAlerts"),
        ("donatex", "DonateX"),
        ("donatty", "Donatty"),
        ("donatepay_ru", "DonatePay"),
        ("donatepay_eu", "DonatePay"),
        ("donatello", "Donatello"),
        ("local", crate::i18n::text("Бот", "Bot")),
    ]
}

struct Link {
    path: PathBuf,
    auth: Mutex<Option<(String, Instant)>>,
    key: watch::Sender<Option<String>>,
    status: Mutex<&'static str>,
}

pub(crate) struct Request {
    name: &'static str,
    pub label: String,
    pub user: String,
    pub query: String,
    pub test: bool,
}

pub struct Hub {
    inner: Shared,
    links: BTreeMap<&'static str, Link>,
    enabled: watch::Sender<bool>,
    dx: Mutex<donatex::Session>,
    last: Mutex<String>,
    stop: tokio::sync::Notify,
    tx: mpsc::Sender<Request>,
    rx: Mutex<Option<mpsc::Receiver<Request>>>,
    receipts: Mutex<Option<VecDeque<String>>>,
    path: PathBuf,
}

pub(super) struct Sink {
    hub: Arc<Hub>,
    provider: &'static str,
}

impl Sink {
    fn connected(&self) {
        *self.hub.links[self.provider].status.lock() = "online";
    }
    // A polled feed can retry a local failure before advancing its cursor.
    fn event(&self, data: &Value) -> bool {
        if let Some(payment) = Payment::read(self.provider, data)
            && let Err(err) = self.hub.submit(self.provider, payment)
        {
            *self.hub.last.lock() =
                crate::tr!("Донат не принят · {err}", "Donation rejected · {err}");
            return false;
        }
        true
    }
}

impl Hub {
    pub fn new(inner: Shared) -> Arc<Self> {
        let dir = inner.lock().dir.clone();
        let enabled = inner.lock().s["donation_rules"]["enabled"] == true;
        let mut dx = donatex::Session::default();
        let links = services()
            .into_iter()
            .map(|(provider, _)| {
                let path = dir.join(format!("donations-{provider}"));
                let (token, status) = match credentials::read(&path) {
                    Ok(Some(v)) if provider == "donatex" && v.is_object() => match dx.restore(v) {
                        Ok(key) => (Some(key), "waiting"),
                        Err(_) => (None, "vault"),
                    },
                    Ok(Some(v)) => (v.as_str().map(str::to_owned), "waiting"),
                    Ok(None) => (None, "off"),
                    Err(_) => (None, "vault"),
                };
                (
                    provider,
                    Link {
                        path,
                        auth: Mutex::new(None),
                        key: watch::channel(token).0,
                        status: Mutex::new(status),
                    },
                )
            })
            .collect();
        let path = dir.join("donation-receipts.json");
        let receipts = Self::load_receipts(&path);
        let (tx, rx) = mpsc::channel(64);
        Arc::new(Self {
            inner,
            links,
            enabled: watch::channel(enabled).0,
            dx: Mutex::new(dx),
            last: Mutex::default(),
            stop: Default::default(),
            tx,
            rx: Mutex::new(Some(rx)),
            receipts: Mutex::new(receipts),
            path,
        })
    }

    pub fn set_enabled(&self, value: bool) {
        self.enabled.send_if_modified(|old| {
            let changed = *old != value;
            *old = value;
            changed
        });
    }

    fn load_receipts(path: &std::path::Path) -> Option<VecDeque<String>> {
        match std::fs::read(path) {
            Ok(raw) => serde_json::from_slice(&raw).ok(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some(VecDeque::new()),
            Err(_) => None,
        }
    }

    fn receipts(&self) -> parking_lot::MutexGuard<'_, Option<VecDeque<String>>> {
        let mut receipts = self.receipts.lock();
        if receipts.is_none() {
            *receipts = Self::load_receipts(&self.path);
        }
        receipts
    }

    pub fn start(self: &Arc<Self>) -> tokio::task::JoinHandle<Result<()>> {
        let rx = self.rx.lock().take().unwrap();
        tokio::spawn(self.clone().run(rx))
    }

    pub async fn shutdown(&self, worker: tokio::task::JoinHandle<Result<()>>) -> Result<()> {
        self.stop.notify_one();
        worker.await?
    }

    async fn run(self: Arc<Self>, mut rx: mpsc::Receiver<Request>) -> Result<()> {
        let mut feeds = tokio::task::JoinSet::new();
        for (provider, _) in services() {
            if provider != "local" {
                feeds.spawn(self.clone().follow(provider));
            }
        }
        feeds.spawn(self.clone().retry_donatex_saves());
        let mut waiting = Vec::new();
        loop {
            let r = tokio::select! {
                biased;
                _ = self.stop.notified() => break,
                Some(r) = rx.recv() => r,
            };
            let name = r.name;
            // Keep the original until the engine has either queued the track or
            // recorded its refusal. Never block exit on a catalogue lookup.
            let result = tokio::select! {
                biased;
                _ = self.stop.notified() => {
                    waiting.push(r);
                    break;
                }
                result = engine::donation(self.inner.clone(), r.query.clone(), r.user.clone(), r.label.clone(), r.test) => result,
            };
            let status = match result {
                Ok(()) => crate::tr!("{name} · Трек в очереди", "{name} · Track queued"),
                Err(e) => {
                    let reason = crate::tr!(
                        "{name} · Заказ не принят. {e}",
                        "{name} · Request rejected. {e}"
                    );
                    self.inner.lock().notice(reason.clone());
                    reason
                }
            };
            *self.last.lock() = status;
        }
        // close rejects new permits, recv waits for a submission that already
        // reserved space and is still committing its receipt on disk.
        rx.close();
        feeds.shutdown().await;
        while let Some(r) = rx.recv().await {
            waiting.push(r);
        }
        self.inner.lock().interrupt_donations(waiting);
        self.flush_donatex()
    }

    async fn follow(self: Arc<Self>, provider: &'static str) {
        let link = &self.links[provider];
        let mut key = link.key.subscribe();
        let mut enabled = self.enabled.subscribe();
        let sink = Sink {
            hub: self.clone(),
            provider,
        };
        let mut delay = 2;
        loop {
            let token = key.borrow_and_update().clone();
            let active = *enabled.borrow_and_update();
            let Some(token) = token.filter(|_| active) else {
                tokio::select! { _=key.changed()=>{}, _=enabled.changed()=>{} }
                delay = 2;
                continue;
            };
            *link.status.lock() = "connecting";
            let started = Instant::now();
            let failed_refresh = if provider == "donatex" {
                match donatex::renew(&self.dx, link, &token).await {
                    Ok(true) => continue,
                    Ok(false) => false,
                    Err(_) => true,
                }
            } else {
                false
            };
            if !failed_refresh {
                tokio::select! {
                    biased;
                    _=key.changed()=>{delay=2;continue;}
                    _=enabled.changed()=>{delay=2;continue;}
                    _=live::listen(&sink,&token)=>{}
                }
            }
            if started.elapsed() > Duration::from_secs(60) {
                delay = 2;
            }
            *link.status.lock() = if failed_refresh { "renew" } else { "retry" };
            tokio::select! {
                _=key.changed()=>delay=2,
                _=enabled.changed()=>delay=2,
                _=tokio::time::sleep(Duration::from_secs(delay))=>delay=(delay*2).min(60),
            }
        }
    }

    pub fn summary(&self) -> Value {
        let receipts_ready = self.receipts().is_some();
        let unsaved = self.dx.lock().unsaved();
        let (instance, port, history_blocked) = {
            let mut e = self.inner.lock();
            (
                e.instance,
                e.s["port"].as_u64().unwrap_or(8735),
                !e.history_available(),
            )
        };
        let mut sources = json!({});
        for (provider, link) in &self.links {
            let saved = link.key.borrow().is_some();
            let reported = *link.status.lock();
            let status = match (saved, reported) {
                (false, "vault") => "vault",
                (false, _) => "off",
                (true, _) if !*self.enabled.borrow() => "paused",
                (true, _) if *provider == "local" => "online",
                _ => reported,
            };
            sources[*provider] = json!({"saved":saved,"status":status});
        }
        sources["donatex"]["unsaved"] = json!(unsaved);
        json!({"instance":instance,"sources":sources,"last":*self.last.lock(),
          "receipts_ready":receipts_ready, "history_blocked":history_blocked,
          "redirect":format!("http://127.0.0.1:{port}/donations/auth"),
          "donatex_redirect":donatex::redirect(port),
          "endpoint":format!("http://127.0.0.1:{port}/api/donations/incoming")})
    }

    pub fn configure(&self, d: &Value) -> Result<Value> {
        let action = d["action"].as_str().unwrap_or_default();
        let provider = d["provider"].as_str().unwrap_or_default();
        let link = self
            .links
            .get(provider)
            .context(crate::i18n::text("Неизвестный сервис", "Unknown service"))?;
        if action == "oauth" && provider == "donatex" {
            return self.authorize_donatex(d["client_id"].as_str().unwrap_or_default());
        }
        if action == "oauth" {
            ensure!(
                provider == "donationalerts",
                crate::i18n::text(
                    "Сервис не поддерживает вход через браузер",
                    "This service does not support browser sign-in"
                )
            );
            let id = d["client_id"].as_str().unwrap_or_default().trim();
            ensure!(
                !id.is_empty() && id.len() <= 32 && id.bytes().all(|c| c.is_ascii_digit()),
                crate::i18n::text("Укажите числовой Client ID", "Enter a numeric Client ID")
            );
            let nonce = format!("{:032x}", rand::random::<u128>());
            let mut url = url::Url::parse("https://www.donationalerts.com/oauth/authorize")?;
            url.query_pairs_mut()
                .append_pair("client_id", id)
                .append_pair("response_type", "token")
                .append_pair("redirect_uri", self.summary()["redirect"].as_str().unwrap())
                .append_pair("scope", "oauth-user-show oauth-donation-subscribe")
                .append_pair("state", &nonce);
            *link.auth.lock() = Some((nonce, Instant::now()));
            crate::open_url(url.as_str());
            return Ok(json!({}));
        }
        // Keep validation, the vault operation and publication in order for
        // this provider, even when two docks submit changes concurrently.
        let mut auth = link.auth.lock();
        if action == "callback" {
            ensure!(
                provider == "donationalerts"
                    && auth
                        .as_ref()
                        .is_some_and(|(key, start)| start.elapsed() < Duration::from_secs(600)
                            && d["state"] == *key),
                crate::i18n::text(
                    "Начните вход заново из плеера",
                    "Restart sign-in from the player"
                )
            );
        }
        *auth = None;
        let dx = (provider == "donatex").then(|| self.dx.lock());
        if action == "disconnect" {
            credentials::delete(&link.path).context(crate::i18n::text(
                "Не удалось удалить ключ из Windows",
                "Could not delete the key from Windows",
            ))?;
            link.key.send_replace(None);
            *link.status.lock() = "off";
        } else {
            ensure!(
                matches!(action, "connect" | "callback"),
                crate::i18n::text("Неизвестное действие", "Unknown action")
            );
            let token = d["token"].as_str().unwrap_or_default().trim();
            ensure!(
                (8..=2400).contains(&token.len())
                    && token.bytes().all(|b| b.is_ascii_graphic())
                    && (!token.contains("://")
                        || provider == "donatello" && poll::widget_key(token).is_some()),
                crate::i18n::text(
                    "Укажите ключ без пробелов и адреса сайта",
                    "Enter the key without spaces or a website address"
                )
            );
            ensure!(
                provider != "local" || token.len() >= 32,
                crate::i18n::text(
                    "Для бота нужен ключ от 32 символов",
                    "The bot key must be at least 32 characters long"
                )
            );
            credentials::write(&link.path, &json!(token)).context(crate::i18n::text(
                "Не удалось сохранить ключ в Windows",
                "Could not save the key in Windows",
            ))?;
            *link.status.lock() = "waiting";
            link.key.send_replace(Some(token.to_owned()));
        }
        if let Some(mut session) = dx {
            session.reset();
        }
        Ok(json!({}))
    }

    pub fn local(&self, auth: &str, d: &Value) -> Result<Value> {
        let token = self.links["local"].key.borrow();
        ensure!(
            token
                .as_ref()
                .is_some_and(|key| auth.strip_prefix("Bearer ") == Some(key.as_str())),
            crate::i18n::text("Неверный ключ бота", "Invalid bot key")
        );
        let event = Payment::read("local", d).context(crate::i18n::text(
            "Проверьте поля доната",
            "Check the donation details",
        ))?;
        self.submit("local", event)
    }

    pub fn preview(&self, d: &Value) -> Result<Value> {
        let e = self.inner.lock();
        let rules = Rules::parse(&d["rules"])?;
        let payment = Payment::read("local", &d["sample"]).context(crate::i18n::text(
            "Проверьте пример",
            "Check the sample donation",
        ))?;
        let query = rules.select(&payment, &e.s)?;
        Ok(json!({"query":query}))
    }

    fn submit(&self, provider: &'static str, payment: Payment) -> Result<Value> {
        let query = {
            let mut e = self.inner.lock();
            let rules = Rules::parse(&e.s["donation_rules"])?;
            ensure!(
                rules.enabled,
                crate::i18n::text(
                    "Заказы за донаты отключены",
                    "Donation requests are disabled"
                )
            );
            if payment.donatex_test && !rules.donatex_tests {
                *self.last.lock() = crate::i18n::text(
                    "Тест DonateX пропущен. Приём тестовых донатов выключен.",
                    "Skipped the DonateX test. Test donations are disabled.",
                )
                .into();
                return Ok(json!({"accepted":false}));
            }
            match rules.select(&payment, &e.s) {
                Ok(query) => {
                    ensure!(
                        e.history_available(),
                        crate::i18n::text(
                            "История заказов недоступна",
                            "Request history is unavailable"
                        )
                    );
                    query
                }
                Err(err) => {
                    *self.last.lock() = crate::tr!("Без заказа · {err}", "No request · {err}");
                    return Ok(json!({"accepted":false,"reason":err.to_string()}));
                }
            }
        };
        // Test receipts must never suppress a payment with the same provider ID.
        let namespace = if payment.donatex_test {
            "donatex-test"
        } else {
            provider
        };
        let id = format!("{namespace}/{}", payment.id);
        let mut receipts = self.receipts();
        let seen = receipts.as_mut().context(crate::i18n::text(
            "Не удалось прочитать историю донатов",
            "Could not read the donation history",
        ))?;
        if seen.contains(&id) {
            return Ok(json!({"accepted":false,"duplicate":true}));
        }
        let permit = self.tx.try_reserve().context(crate::i18n::text(
            "Очередь проверок заполнена",
            "The verification queue is full",
        ))?;
        let mut next = seen.clone();
        next.push_back(id);
        while next.len() > 4096 {
            next.pop_front();
        }
        store::write_json(&self.path, &json!(next)).context(crate::i18n::text(
            "Не удалось сохранить номер доната",
            "Could not save the donation ID",
        ))?;
        *seen = next;
        *self.last.lock() = crate::i18n::text("Проверяю трек…", "Checking the track…").into();
        let name = if payment.donatex_test {
            crate::i18n::text("Тест DonateX", "DonateX test")
        } else {
            services()
                .into_iter()
                .find(|(k, _)| *k == provider)
                .unwrap()
                .1
        };
        permit.send(Request {
            name,
            label: format!("{name} · {} {}", payment.amount, payment.currency),
            test: payment.donatex_test,
            user: payment.user,
            query,
        });
        Ok(json!({"accepted":true}))
    }
}
