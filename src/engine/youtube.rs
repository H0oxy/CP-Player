use super::*;
use crate::{
    i18n::text,
    music::youtube::{Source as Login, watch_url},
};

pub(super) struct Challenge {
    pub id: u64,
    pub choice: Option<Selection>,
}

impl Engine {
    // A clicked row may still be loading while the previous song plays.
    // Preserve the choice without committing a skip or stopping its predecessor.
    pub(super) fn challenge_selection(&mut self) -> bool {
        let Some(s) = &self.selection else {
            return false;
        };
        if s.item.is_request() || !self.valid_choice(s) || watch_url(s.item.url()).is_none() {
            return false;
        }
        self.youtube_source = None;
        self.youtube_prompt = Some(Challenge {
            id: self.id(),
            choice: self.selection.take(),
        });
        self.wake();
        true
    }

    fn youtube_target(&self) -> Option<(&Entry, u64)> {
        let prompt = self.youtube_prompt.as_ref()?;
        let item = match &prompt.choice {
            Some(s) if self.selection.is_none() && self.valid_choice(s) => &s.item,
            None if self.paused && !self.orders.iter().any(Entry::is_request) => {
                self.current.as_ref()?
            }
            _ => return None,
        };
        Some((item, prompt.id))
    }

    pub(super) fn youtube_prompt_view(&self) -> Value {
        match self.youtube_target() {
            Some((entry, id)) => {
                json!({"id":id, "eid":entry.id,"title":string(&entry.meta, "title")})
            }
            None => Value::Null,
        }
    }

    fn challenged(&self, d: &Value) -> Result<&Entry, &'static str> {
        self.youtube_target()
            .filter(|(entry, id)| {
                d["prompt"] == *id
                    && d["instance"] == self.instance
                    && d["eid"] == entry.id
                    && self.proxy == string(&self.s, "music_proxy")
                    && !entry.is_request()
                    && entry.alternative.is_none()
                    && watch_url(entry.url()).is_some()
            })
            .map(|(entry, _)| entry)
            .ok_or_else(|| {
                text(
                    "Запрос входа устарел. Повторите воспроизведение.",
                    "This sign-in request has expired. Try playing the track again.",
                )
            })
    }

    pub(crate) async fn youtube(inner: &Shared, d: &Value) -> Result<Value, &'static str> {
        if d["action"] == "disconnect" {
            let mut e = inner.lock();
            if d["instance"] == e.instance {
                e.youtube_source = None;
                e.wake();
            }
            return Ok(json!({}));
        }
        // Multiple local docks can be showing the same challenge.
        static SIGN_IN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _guard = SIGN_IN
            .try_lock()
            .map_err(|_| text("Вход уже выполняется", "Sign-in is already in progress"))?;
        let (page, proxy, interrupted) = {
            let e = inner.lock();
            let entry = e.challenged(d)?;
            (
                entry.url().to_owned(),
                e.proxy.clone(),
                e.interrupted.clone().notified_owned(),
            )
        };
        let Some(source) = Login::choose(string(d, "source")).await? else {
            return Ok(json!({"cancelled":true}));
        };
        // The native picker and the helper can both outlive a song change.
        inner.lock().challenged(d)?;
        let track = tokio::select! {
            biased;
            _ = interrupted => return Ok(json!({"cancelled":true})),
            result = music::URGENT.scope(None, source.resolve(&page, &proxy)) => result?,
        };
        let mut e = inner.lock();
        e.challenged(d)?;
        let ready = Arc::new(OnceCell::new_with(Some(Ok(Arc::new(track)))));
        if d["remember"] == true {
            e.youtube_source = Some(Arc::new(source));
        }
        // Reuse the normal play path, including policy checks and cache handling.
        if let Some(mut selection) = e.youtube_prompt.take().and_then(|p| p.choice) {
            selection.item.ready = ready;
            e.arm(selection.mode, selection.item);
        } else {
            e.current.as_mut().unwrap().ready = ready;
            e.command(&json!({"cmd":"pause","eid":d["eid"],"instance":d["instance"]}));
        }
        Ok(json!({}))
    }
}
