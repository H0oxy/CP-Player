//! Device login, Helix rewards and EventSub for the local control panel.
pub(crate) mod access;
mod api;
mod credentials;
mod eventsub;
mod redemptions;
#[cfg(test)]
mod tests;

use self::api::{Api, ClientIssue, REWARDS};
use self::redemptions::Pending;
use crate::Shared;
use anyhow::{Context, Result, bail, ensure};
use parking_lot::Mutex;
use reqwest::Method;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

pub(crate) const MAX_ORDERS: usize = 128;

#[derive(Clone)]
pub(crate) struct Reward {
    pub broadcaster_id: String,
    pub reward_id: String,
}

impl Reward {
    fn new(api: &Api, rid: &str) -> Self {
        Self {
            broadcaster_id: api.bid.clone(),
            reward_id: rid.to_owned(),
        }
    }
}

pub(crate) struct Decision {
    pub played: bool,
    pub reward: Option<Reward>,
}

impl Decision {
    fn matches(&self, api: &Api, rid: &str) -> bool {
        self.reward
            .as_ref()
            .is_none_or(|r| r.broadcaster_id == api.bid && r.reward_id == rid)
    }
}

#[derive(Clone)]
pub struct Twitch {
    engine: Shared,
    state: Arc<Mutex<State>>,
    commands: Arc<tokio::sync::Mutex<()>>,
    rotation: Arc<tokio::sync::Mutex<()>>,
    send_answers: Arc<Notify>,
    rescan: Arc<Notify>,
    pub(crate) chat_changed: Arc<Notify>,
}

#[derive(Default)]
struct State {
    api: Option<Arc<Api>>,
    session: Option<JoinHandle<()>>,
    busy: bool,
    client_issue: Option<ClientIssue>,
    online: bool,
    chat_online: bool,
    points_retry: Option<Arc<Notify>>,
    code: Value,
    rewards: Vec<Value>,
    unlinked: Vec<Value>,
    unsaved: bool,
    seen: HashSet<String>,
    recent: VecDeque<String>,
    fulfilled_before_add: VecDeque<String>,
    pending: HashMap<String, Pending>,
    restoring: HashSet<String>,
}

fn reward_body(d: &Value) -> Result<Value> {
    let title: String = d["title"]
        .as_str()
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(45)
        .collect();
    ensure!(
        !title.is_empty(),
        crate::i18n::text("Нужно название", "Enter a title")
    );
    let prompt: String = d["prompt"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(crate::i18n::text(
            "Ссылка на YouTube или SoundCloud либо название песни",
            "A YouTube or SoundCloud link, or a song title",
        ))
        .chars()
        .take(200)
        .collect();
    let cooldown = d["cooldown"].as_i64().unwrap_or(0).clamp(0, 604800);
    let mut body = json!({
        "title": title, "prompt": prompt, "cost": d["cost"].as_i64().unwrap_or(1).max(1),
        "is_user_input_required": d["no_input"] != true, "is_global_cooldown_enabled": cooldown > 0
    });
    if cooldown > 0 {
        body["global_cooldown_seconds"] = json!(cooldown);
    }
    Ok(body)
}

fn reward_view(r: &Value) -> Value {
    let gc = &r["global_cooldown_setting"];
    json!({
        "id":r["id"], "title":r["title"], "cost":r["cost"],
        "prompt":r["prompt"].as_str().unwrap_or(""),
        "enabled":r["is_enabled"].as_bool().unwrap_or(true),
        "auto_fulfill":r["should_redemptions_skip_request_queue"] == true,
        "no_input":r["is_user_input_required"] == false,
        "cooldown": if gc["is_enabled"] == true { gc["global_cooldown_seconds"].as_u64().unwrap_or(0) } else { 0 }
    })
}

impl Twitch {
    pub fn new(inner: Shared) -> Self {
        Self {
            engine: inner,
            state: Default::default(),
            commands: Default::default(),
            rotation: Default::default(),
            send_answers: Default::default(),
            rescan: Default::default(),
            chat_changed: Default::default(),
        }
    }

    fn client_id(&self) -> String {
        self.engine.lock().s["client_id"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    fn path(&self) -> PathBuf {
        self.engine.lock().dir.join("player_token.json")
    }

    pub fn saved_login(&self) -> bool {
        let path = self.path();
        credentials::legacy(&path).is_ok_and(|token| token.is_some())
            || (!self.client_id().is_empty() && credentials::read(&path).is_ok_and(|v| v.is_some()))
    }

    fn notice(&self, message: impl std::fmt::Display) {
        self.engine.lock().notice(format!("Twitch: {message}"));
    }

    pub fn state(&self) -> Value {
        let client_id = self.client_id();
        let s = self.state.lock();
        let login = s.api.as_ref().map_or("", |api| api.login.as_str());
        json!({
            "login":login, "online":s.online, "busy":s.busy, "code":s.code, "client_id":client_id,
            "client_issue":s.client_issue.map(|issue| issue.to_string()),
            "secret_required":matches!(s.client_issue, Some(ClientIssue::MissingSecret | ClientIssue::InvalidSecret)),
            "chat_access":s.api.as_ref().is_some_and(|a|a.chat), "chat_online":s.chat_online,
            "role_scopes":s.api.as_ref().map(|a| &a.granted),
            "rewards":s.rewards.iter().map(reward_view).collect::<Vec<_>>(),
            "unlinked":s.unlinked.iter().map(reward_view).collect::<Vec<_>>(),
            "points_unavailable":s.points_retry.is_some(), "unsaved":s.unsaved
        })
    }

    // Both OBS and the panel poll this frequently. Only the Twitch tab needs
    // the complete reward list and the login flow.
    pub fn presence(&self) -> Value {
        let configured = !self.client_id().is_empty();
        let s = self.state.lock();
        json!({
            "login": s.api.as_ref().map_or("", |api| api.login.as_str()),
            "online": s.online, "busy":s.busy, "client_id": configured,
            "points_unavailable":s.points_retry.is_some()
        })
    }

    pub fn start(&self) {
        self.begin(false);
    }

    fn begin(&self, interactive: bool) {
        let cid = self.client_id();
        let mut state = self.state.lock();
        if cid.is_empty() || state.busy || state.api.is_some() {
            return;
        }
        state.busy = true;
        state.client_issue = None;
        let this = self.clone();
        state.session = Some(tokio::spawn(async move {
            let result = this.connect(cid, interactive).await;
            {
                let mut s = this.state.lock();
                s.busy = false;
                s.code = Value::Null;
                s.client_issue = result
                    .as_ref()
                    .err()
                    .and_then(|e| e.downcast_ref::<ClientIssue>())
                    .copied();
                if let Ok(api) = &result {
                    s.api = api.clone();
                }
            }
            match result {
                Ok(Some(api)) => {
                    let issue = tokio::select! {
                        _ = this.listen(&api) => None,
                        _ = this.chat_loop(&api) => unreachable!(),
                        result = this.check_token(&api) => result,
                        _ = this.send_loop(&api) => unreachable!(),
                        _ = this.persist_login(&api) => unreachable!(),
                    };
                    // Stop the expired session before allowing another login.
                    // A client configuration problem leaves the grant recoverable.
                    let _guard = this.commands.lock().await;
                    let _rotation = this.rotation.lock().await;
                    this.state.lock().session.take();
                    this.engine.lock().cancel_orders();
                    *this.state.lock() = State {
                        client_issue: issue,
                        ..State::default()
                    };
                    if let Some(problem) = issue {
                        this.notice(problem);
                        return;
                    }
                    if let Err(e) = credentials::clear(&this.path()) {
                        this.notice(e);
                    }
                    this.notice(crate::i18n::text(
                        "Доступ к каналу отозван. Войдите в Twitch заново",
                        "Channel access revoked. Sign in to Twitch again",
                    ));
                }
                Ok(None) => (),
                Err(e) => this.notice(e),
            }
        }));
    }

    async fn connect(&self, cid: String, interactive: bool) -> Result<Option<Arc<Api>>> {
        // Windows may still be bringing the credential store online at logon.
        // A read error is not an empty store and must not start a new grant.
        let mut delay = 1;
        let mut api = loop {
            match Api::new(cid.clone(), self.path()) {
                Ok(api) => break api,
                Err(e) if !interactive && e.is::<std::io::Error>() && delay <= 8 => {
                    sleep(Duration::from_secs(delay)).await;
                    delay *= 2;
                }
                Err(e) => return Err(e),
            }
        };
        api.rotation = self.rotation.clone();
        {
            let engine = self.engine.lock();
            let config = &engine.s["interaction"];
            api.request_chat = config["enabled"] == true;
            api.role_scopes = access::scopes(config);
        }
        if !self.login(&mut api, interactive).await? {
            return Ok(None);
        }
        self.state.lock().code = Value::Null;
        Ok(Some(Arc::new(api)))
    }

    async fn login(&self, api: &mut Api, interactive: bool) -> Result<bool> {
        let mut delay = 1;
        loop {
            let result = api
                .login(interactive, |code, uri| {
                    self.state.lock().code = json!({"code":code, "uri":uri});
                    crate::open_url(uri);
                })
                .await;
            match result {
                Err(e) if !interactive && !e.is::<ClientIssue>() => {
                    if delay == 1 {
                        self.notice(crate::tr!(
                            "Не удалось проверить вход, повторю автоматически: {e}",
                            "Could not verify sign-in. Retrying automatically: {e}"
                        ));
                    }
                    sleep(Duration::from_secs(delay)).await;
                    delay = (delay * 2).min(60);
                }
                Ok(false) if !interactive && api.has_token().await => {
                    self.notice(crate::i18n::text(
                        "Сохранённый вход недействителен. Войдите в Twitch заново",
                        "Your saved sign-in is no longer valid. Sign in to Twitch again",
                    ));
                    return Ok(false);
                }
                other => return other,
            }
        }
    }

    async fn persist_login(&self, api: &Api) {
        loop {
            api.retry_save.notified().await;
            if !api.save_pending().await {
                continue;
            }
            self.notice(crate::i18n::text(
                "Не удалось сохранить вход в диспетчере учётных данных Windows. Повторю автоматически",
                "Could not save your Twitch credentials in Windows. Retrying automatically",
            ));
            let mut delay = 1;
            loop {
                sleep(Duration::from_secs(delay)).await;
                if api.flush().await.is_ok() {
                    self.notice(crate::i18n::text(
                        "Вход в Twitch сохранён",
                        "Twitch sign-in saved",
                    ));
                    break;
                }
                delay = (delay * 2).min(60);
            }
        }
    }

    async fn check_token(&self, api: &Api) -> Option<ClientIssue> {
        let mut delay = api.validation_delay();
        let mut retrying = false;
        loop {
            sleep(delay).await;
            match api.revalidate().await {
                Ok(true) => {
                    delay = api.validation_delay();
                    retrying = false;
                }
                Ok(false) => return None,
                Err(e) => {
                    if let Some(issue) = e.downcast_ref::<ClientIssue>() {
                        return Some(*issue);
                    }
                    if !retrying {
                        retrying = true;
                        self.notice(crate::tr!(
                            "Не удалось проверить доступ к каналу: {e}",
                            "Could not verify channel access: {e}"
                        ));
                    }
                    delay = Duration::from_secs(60);
                }
            }
        }
    }

    fn ids(&self) -> Vec<String> {
        self.state
            .lock()
            .rewards
            .iter()
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect()
    }

    fn known_ids(&self) -> Vec<String> {
        self.engine.lock().s["rewards"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect()
    }

    fn save_ids(&self, ids: Vec<String>) -> Result<()> {
        let result = {
            let mut e = self.engine.lock();
            e.s["rewards"] = json!(ids);
            e.try_save_settings()
        };
        self.state.lock().unsaved = result.is_err();
        result.context(crate::i18n::text(
            "Награды уже изменены, но их ID не сохранены. Повторите сохранение, не создавая награду заново",
            "The rewards changed, but their IDs were not saved. Retry saving without creating the reward again",
        ))
    }

    async fn refresh(&self, api: &Api) -> Result<()> {
        let d = api
            .request(
                Method::GET,
                REWARDS,
                &[
                    ("broadcaster_id", &api.bid),
                    ("only_manageable_rewards", "true"),
                ],
                Value::Null,
            )
            .await?;
        let rows = d["data"].as_array().context(crate::i18n::text(
            "Нет списка наград Twitch",
            "Missing Twitch rewards list",
        ))?;
        // Keep IDs for other accounts on disk. A temporary switch must not
        // discard the ability to settle their outstanding redemptions.
        let ids = self.known_ids();
        let (linked, unlinked) = rows
            .iter()
            .filter(|r| r["id"].is_string())
            .cloned()
            .partition(|r| ids.iter().any(|id| r["id"] == *id));
        let mut s = self.state.lock();
        s.rewards = linked;
        s.unlinked = unlinked;
        Ok(())
    }

    async fn reward_command(&self, cmd: &str, d: &Value) -> Result<()> {
        let api = self.state.lock().api.clone().context(crate::i18n::text(
            "Сначала войдите в Twitch",
            "Sign in to Twitch first",
        ))?;
        if cmd == "tw_refresh" {
            return self.refresh(&api).await;
        }
        let mut ids = self.known_ids();
        let mut query = vec![("broadcaster_id", api.bid.as_str())];
        let rid = d["rid"].as_str().unwrap_or("");
        if cmd == "tw_save" {
            return self.save_ids(ids);
        }
        if cmd == "tw_link" {
            {
                let mut s = self.state.lock();
                let index =
                    s.unlinked
                        .iter()
                        .position(|r| r["id"] == rid)
                        .context(crate::i18n::text(
                            "Награда не найдена. Обновите список",
                            "Reward not found. Refresh the list",
                        ))?;
                let row = s.unlinked.remove(index);
                s.rewards.push(row);
            }
            ids.push(rid.to_owned());
            self.rescan.notify_one();
            return self.save_ids(ids);
        }
        let (method, body) = if cmd == "tw_create" {
            ensure!(
                !self.state.lock().unsaved,
                crate::i18n::text(
                    "Сначала повторите сохранение ID наград",
                    "Retry saving the reward IDs first"
                )
            );
            let mut body = reward_body(d)?;
            body["is_enabled"] = json!(true);
            (Method::POST, body)
        } else {
            ensure!(
                self.ids().iter().any(|id| id == rid),
                crate::i18n::text("Награда не найдена", "Reward not found")
            );
            query.push(("id", rid));
            match cmd {
                "tw_delete" => (Method::DELETE, Value::Null),
                "tw_update" => (Method::PATCH, reward_body(d)?),
                "tw_toggle" => (Method::PATCH, json!({"is_enabled":d["enabled"]==true})),
                _ => bail!(crate::i18n::text(
                    "Неизвестная команда Twitch",
                    "Unknown Twitch command"
                )),
            }
        };
        let response = if cmd == "tw_delete" {
            self.delete_reward(&api, rid).await?;
            Value::Null
        } else {
            api.request(method, REWARDS, &query, body).await?
        };
        {
            let mut s = self.state.lock();
            if cmd == "tw_delete" {
                s.rewards.retain(|r| r["id"] != rid);
                ids.retain(|id| id != rid);
            } else {
                let row = &response["data"][0];
                let id = row["id"].as_str().context(crate::i18n::text(
                    "Twitch не вернул награду",
                    "Twitch did not return the reward",
                ))?;
                if cmd == "tw_create" {
                    ids.push(id.to_string());
                }
                if let Some(old) = s.rewards.iter_mut().find(|r| r["id"] == id) {
                    *old = row.clone();
                } else {
                    s.rewards.push(row.clone());
                }
            }
        }
        if cmd == "tw_create" || cmd == "tw_delete" {
            self.save_ids(ids)?;
        }
        Ok(())
    }

    pub async fn command(&self, d: &Value) -> Result<Value> {
        let _guard = self.commands.lock().await;
        match d["cmd"].as_str().unwrap_or("") {
            "tw_login" => {
                if let Some(secret) = d["client_secret"].as_str() {
                    let id = self.client_id();
                    let issue = self.state.lock().client_issue;
                    ensure!(
                        !id.is_empty()
                            && d["client_id"] == id
                            && d["instance"] == self.engine.lock().instance
                            && matches!(
                                issue,
                                Some(ClientIssue::MissingSecret | ClientIssue::InvalidSecret)
                            ),
                        crate::i18n::text("Обновите вкладку Twitch", "Refresh the Twitch tab")
                    );
                    credentials::set_secret(&self.path(), &id, secret.trim())?;
                } else if let Some(cid) = d["client_id"].as_str() {
                    self.change_id(cid).await?;
                }
                ensure!(
                    !self.client_id().is_empty(),
                    crate::i18n::text(
                        "Укажите Client ID приложения Twitch",
                        "Enter your Twitch app Client ID"
                    )
                );
                self.begin(true);
            }
            "tw_open" => {
                if let Some(uri) = self.state.lock().code["uri"].as_str() {
                    crate::open_url(uri);
                }
            }
            "tw_logout" => self.logout().await?,
            "tw_retry_points" => {
                if let Some(retry) = self.state.lock().points_retry.take() {
                    retry.notify_one();
                }
            }
            cmd => self.reward_command(cmd, d).await?,
        }
        Ok(json!({}))
    }

    async fn change_id(&self, cid: &str) -> Result<()> {
        let cid = crate::store::normalize_client_id(cid);
        if cid != self.client_id() {
            self.logout().await?;
            let mut e = self.engine.lock();
            let old = e.s["client_id"].take();
            e.s["client_id"] = json!(cid);
            if let Err(error) = e.try_save_settings() {
                e.s["client_id"] = old;
                return Err(error);
            }
        }
        Ok(())
    }

    pub async fn apply_client_id(&self, cid: &str) -> Result<()> {
        let _guard = self.commands.lock().await;
        self.change_id(cid).await
    }

    async fn stop(&self) {
        let session = self.state.lock().session.take();
        if let Some(session) = session {
            session.abort();
            let _ = session.await;
        }
        // Also wait for a rotation cancelled during startup, before the
        // validated account was installed in state.api.
        drop(self.rotation.lock().await);
        let decisions: HashMap<_, _> = {
            let mut engine = self.engine.lock();
            engine.cancel_orders();
            engine.pending_answers().into_iter().collect()
        };
        let api = {
            let mut state = self.state.lock();
            state.online = false;
            for (id, pending) in &mut state.pending {
                // A playback result may still be in the main loop's channel.
                pending
                    .answer
                    .get_or_insert_with(|| decisions.get(id).copied().unwrap_or(false));
            }
            state.api.clone()
        };
        if let Some(api) = api {
            if timeout(Duration::from_secs(10), self.drain_answers(&api))
                .await
                .is_err()
            {
                self.notice(crate::i18n::text(
                    "Заказы без подтверждения будут проверены при следующем входе в канал",
                    "Unconfirmed requests will be checked the next time you sign in to this channel",
                ));
            }
            if let Err(e) = api.flush().await {
                self.notice(crate::tr!(
                    "Не удалось сохранить вход в Twitch: {e}",
                    "Could not save your Twitch sign-in: {e}"
                ));
            }
        }
        *self.state.lock() = State::default();
    }

    async fn logout(&self) -> Result<()> {
        self.stop().await;
        credentials::clear(&self.path())
    }

    pub async fn shutdown(&self) {
        let _guard = self.commands.lock().await;
        self.stop().await;
    }
}
