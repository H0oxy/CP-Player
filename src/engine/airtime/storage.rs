//! Atomic archive snapshots at stream boundaries. Periodic checkpoints
//! serialize only the ongoing broadcast, never the older sessions.
use super::*;

#[derive(Serialize)]
#[serde(untagged)]
enum Snapshot {
    Archive(VecDeque<Session>),
    Current(Session),
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        data => Ok(Some(serde_json::from_slice(&data?)?)),
    }
}

impl Airtime {
    pub(in crate::engine) fn load(dir: &Path) -> Self {
        let mut ledger = Self::default();
        let load = |ledger: &mut Self| -> Result<()> {
            ledger.sessions = read(&dir.join(FILE))?.unwrap_or_default();
            if let Some(first) = ledger.sessions.front_mut()
                && first.ended.is_none()
                && let Some(live) = read::<Session>(&dir.join(LIVE))?
                && live.id == first.id
                && live.ticket == first.ticket
            {
                *first = live;
            }
            ledger.trim();
            Ok(())
        };
        if load(&mut ledger).is_err() {
            ledger.blocked = true;
            ledger.error = Some(
                crate::i18n::text(
                    "Не удалось прочитать историю эфиров. Файлы airtime сохранены без изменений.",
                    "Could not read stream history. The airtime files were left intact.",
                )
                .into(),
            );
        }
        ledger
    }

    fn snapshot(&self, dir: &Path) -> (PathBuf, Snapshot) {
        if !self.archive
            && let Some(s) = self.sessions.front()
            && s.ended.is_none()
        {
            (dir.join(LIVE), Snapshot::Current(s.clone()))
        } else {
            (dir.join(FILE), Snapshot::Archive(self.sessions.clone()))
        }
    }

    fn written(&mut self, ok: bool) {
        self.dirty = !ok;
        self.retry = (!ok).then(|| Instant::now() + Duration::from_secs(15));
        if ok {
            self.archive = false;
        }
        if self.error.is_some() != self.dirty {
            self.rev += 1;
            self.error = (!ok).then(|| {
                crate::i18n::text(
                    "История эфиров осталась в памяти. Проверьте доступ к файлам airtime.",
                    "Stream history is in memory only. Check access to the airtime files.",
                )
                .into()
            });
        }
    }
}

impl Engine {
    pub(crate) async fn flush_airtime(inner: &Shared) {
        let ((path, rows), rev) = {
            let e = inner.lock();
            let a = &e.airtime;
            if a.blocked || !a.dirty || a.retry.is_some_and(|t| t > Instant::now()) {
                return;
            }
            (a.snapshot(&e.dir), a.rev)
        };
        let file = path.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            store::prepare_json(&file, &rows, serde_json::ser::CompactFormatter)
        })
        .await;
        let mut e = inner.lock();
        if e.airtime.rev == rev {
            let ok = prepared.is_ok_and(|r| r.is_ok_and(|tmp| tmp.persist(path).is_ok()));
            e.airtime.written(ok);
            if e.airtime.rev != rev {
                e.events.state_changed();
            }
        }
    }

    pub(crate) fn save_airtime_on_exit(&mut self) {
        let a = &mut self.airtime;
        if !a.blocked && (a.dirty || a.live()) {
            a.sample(
                self.current.as_ref(),
                self.playback.audible_seconds(),
                now(),
            );
            let (path, rows) = a.snapshot(&self.dir);
            a.written(store::write_compact_json(&path, &rows).is_ok());
        }
    }
}
