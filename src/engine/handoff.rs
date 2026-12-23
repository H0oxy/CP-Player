//! Keep the audible entry and its device clocks alive until a manual selection has PCM.
use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Next,
    Queue,
    History,
    Playlist,
    Previous,
    Restart,
}

pub(super) struct Selection {
    pub token: u64,
    pub item: Entry,
    pub mode: Mode,
}

impl Engine {
    pub(super) fn target(&self) -> Option<u64> {
        self.selection
            .as_ref()
            .map(|s| s.token)
            .or_else(|| self.immediate().map(|e| e.id))
    }

    pub(super) fn arm(&mut self, mode: Mode, item: Entry) {
        self.youtube_prompt = None;
        // The commit policy may change from automatic to manual while the
        // same request is opening. Keep polling its existing preparation.
        let token = if let Some(s) = &self.selection
            && s.item.id == item.id
            && s.item.resume_at == item.resume_at
            && s.item.gain == item.gain
        {
            s.token
        } else if self.immediate().is_some_and(|head| head.id == item.id) {
            item.id
        } else {
            self.id()
        };
        self.selection = Some(Selection { token, item, mode });
        self.wake();
    }

    // A click moves a private cursor. The playlist position, queue ownership
    // and redemption decisions change only when the chosen audio can start.
    pub(super) fn skip_live(&mut self) -> bool {
        let cursor = self
            .selection
            .as_ref()
            .or_else(|| self.youtube_prompt.as_ref()?.choice.as_ref())
            .filter(|s| {
                matches!(s.mode, Mode::Next | Mode::Queue | Mode::Playlist) && self.valid_choice(s)
            });
        let priority = self.immediate().is_some();
        let previous = cursor.map(|s| &s.item);
        let mut queue = self.orders.iter().filter(|e| !priority || e.is_request());
        let first = queue.clone().next();
        let queued = match previous {
            Some(item) if matches!(item.origin, Origin::Playlist(_)) && !priority => None,
            Some(item) if queue.any(|e| e.id == item.id) => queue.next(),
            _ => first,
        };
        // At the end of the queue, allow browsing the playlist as well.
        // A priority request would interrupt that playlist immediately.
        let stay = self.s["orders_first"] == true && self.orders.iter().any(Entry::is_request)
            || self.lib.peek().is_none();
        let next = if let Some(item) = queued.or_else(|| first.filter(|_| stay)) {
            if previous.is_some_and(|p| p.id == item.id) {
                return true;
            }
            Some(item.clone())
        } else if let Some((pl, i)) = self.lib.peek() {
            let index = previous
                .and_then(|item| match &item.origin {
                    Origin::Playlist(pid) if pid == &pl.id => self.lib.find(pid, item.url()),
                    _ => None,
                })
                .map_or(i, |at| (at + 1) % pl.tracks.len());
            let pid = pl.id.clone();
            self.predict_song(&pid, index)
        } else {
            None
        };
        let Some(item) = next else { return false };
        self.arm(Mode::Next, item);
        true
    }

    pub(super) fn pending_view(&self) -> Option<Value> {
        let item = if let Some(choice) = &self.selection {
            if !self.valid_choice(choice) {
                return None;
            }
            &choice.item
        } else {
            self.immediate()?
        };
        let mut view = item.view();
        if let Origin::Playlist(pid) = &item.origin {
            view["playlist_id"] = json!(pid);
            view["url"] = json!(item.url());
        }
        Some(view)
    }

    fn discard_choice(&mut self, item: &Entry, reason: &str) {
        if let Origin::Playlist(pid) = &item.origin {
            if let Some(i) = self.lib.find(pid, item.url()) {
                self.lib.set_pos(pid, i + 1);
            }
            self.clear_resume(item);
        } else if let Some(queued) = self.remove_queued(item.id) {
            self.answer(&queued, false, reason);
        }
    }

    fn clear_resume(&mut self, item: &Entry) {
        self.resume.take_if(|(e, _)| e.id == item.id);
        self.earlier.remove(item.url());
    }

    pub(super) fn valid_choice(&self, choice: &Selection) -> bool {
        match &choice.item.origin {
            // A history selection is prepared directly, without enqueuing a copy.
            Origin::Manual if choice.mode == Mode::History => true,
            Origin::Playlist(pid) if choice.mode != Mode::Restart => {
                self.lib.find(pid, choice.item.url()).is_some()
                    && (choice.mode != Mode::Next || *pid == self.lib.active)
            }
            Origin::Order(_) | Origin::Donation(_) | Origin::Manual | Origin::Test
                if choice.mode != Mode::Restart =>
            {
                self.orders.iter().any(|e| e.id == choice.item.id)
            }
            _ => true,
        }
    }

    pub(super) fn fail_choice(&mut self, reason: &str) {
        let choice = self.selection.take().unwrap();
        if self.valid_choice(&choice) {
            if matches!(choice.mode, Mode::Queue | Mode::Next) {
                self.discard_choice(&choice.item, reason);
            }
            if !matches!(choice.item.origin, Origin::Order(_) | Origin::Donation(_))
                || choice.mode == Mode::Restart
            {
                self.notice(crate::tr!(
                    "Не играет «{}»: {reason}",
                    "Cannot play “{}”: {reason}",
                    string(&choice.item.meta, "title")
                ));
            }
        }
        self.wake();
    }

    // Re-read the queued entry at commit time to keep Twitch's latest fulfillment state.
    pub(super) fn activate(&mut self, choice: Selection, ended: bool) {
        let mut item = choice.item;
        match choice.mode {
            Mode::Next => {
                if matches!(item.origin, Origin::Playlist(_)) {
                    self.clear_resume(&item);
                } else {
                    item = self.remove_queued(item.id).unwrap();
                }
                self.finish_current(ended);
                let at = item.resume_at;
                self.select_entry(item, at);
            }
            Mode::Queue => {
                if ended {
                    self.finish_current(true);
                }
                self.play_now(item.id);
            }
            Mode::History => {
                if ended {
                    self.finish_current(true);
                }
                self.play_selected(item);
            }
            Mode::Playlist => {
                if ended {
                    self.finish_current(true);
                }
                self.play_playlist_entry(item);
            }
            Mode::Previous => {
                self.previous.pop_back();
                if ended {
                    self.finish_current(true);
                } else {
                    self.requeue(0.);
                }
                self.select_entry(item, 0.);
            }
            Mode::Restart => self.interrupt(0.),
        }
    }
}
