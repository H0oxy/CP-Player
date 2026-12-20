//! Keep the audible entry and its device clocks alive until a manual selection has PCM.
use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Next,
    Queue,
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
        self.selection = Some(Selection {
            token: self.id(),
            item,
            mode,
        });
        self.wake();
    }

    // A second Next skips the pending choice, not the song still on the output.
    pub(super) fn skip_live(&mut self) -> bool {
        if let Some(s) = self.selection.take()
            && s.mode == Mode::Next
        {
            self.discard_choice(&s.item, "пропущен стримером");
        }
        let Some(mut item) = self
            .immediate()
            .cloned()
            .or_else(|| self.lookahead().into_iter().next())
        else {
            return false;
        };
        if let Some((_, at)) = self.resume.as_ref().filter(|(song, _)| song.id == item.id) {
            item.resume_at = *at;
        }
        self.arm(Mode::Next, item);
        true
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
            Origin::Playlist(pid) if choice.mode != Mode::Restart => {
                self.lib.find(pid, choice.item.url()).is_some()
                    && (choice.mode != Mode::Next || *pid == self.lib.active)
            }
            Origin::Order(_) | Origin::Manual | Origin::Test if choice.mode != Mode::Restart => {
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
            if !matches!(choice.item.origin, Origin::Order(_)) || choice.mode == Mode::Restart {
                self.notice(format!(
                    "Не играет «{}»: {reason}",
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
