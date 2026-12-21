//! Resolve stop-list labels from trusted local metadata only on demand.
use super::*;

impl Engine {
    pub fn blacklist_titles(&self) -> HashMap<String, String> {
        self.lookup_titles(
            self.s["blacklist"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
    }

    pub fn blacklist_title(&self, entry: &str) -> Option<String> {
        self.lookup_titles(std::iter::once(entry)).remove(entry)
    }

    fn saved_title(&self, key: &str, aliases: &[&str]) -> Option<String> {
        for &entry in aliases {
            if let Some(title) = self.s["blacklist_titles"][entry].as_str()
                && let Some(name) = store::blacklist_name(entry, title)
            {
                return Some(name.to_owned());
            }
        }
        let cached = self.cache.file(key)?;
        let meta = &cached.track.meta;
        let url = string(meta, "url");
        if url_key(url) != key {
            return None;
        }
        store::blacklist_name(url, string(meta, "title")).map(str::to_owned)
    }

    fn lookup_titles<'a>(&self, entries: impl Iterator<Item = &'a str>) -> HashMap<String, String> {
        // Keep the original strings for removal, but resolve all aliases in a
        // single pass. Word filters never need a catalogue lookup.
        let mut missing: HashMap<String, Vec<&str>> = HashMap::new();
        for entry in entries.filter(|s| s.contains('/')) {
            missing
                .entry(url_key(entry.trim()))
                .or_default()
                .push(entry);
        }
        let mut titles = HashMap::new();
        missing.retain(|key, aliases| {
            let Some(name) = self.saved_title(key, aliases) else {
                return true;
            };
            for entry in aliases {
                titles.insert((*entry).to_owned(), name.clone());
            }
            false
        });

        let tracks = self
            .current
            .iter()
            .chain(&self.orders)
            .chain(self.previous.iter().rev())
            .chain(self.resume.iter().map(|(entry, _)| entry))
            .chain(self.upcoming.iter().map(|job| &job.item))
            .map(|entry| &entry.meta)
            .chain(self.log.iter().rev())
            .chain(self.lib.lists.iter().flat_map(|list| list.tracks.iter()));
        for meta in tracks {
            if missing.is_empty() {
                break;
            }
            let url = string(meta, "url");
            if let std::collections::hash_map::Entry::Occupied(hit) = missing.entry(url_key(url))
                && let Some(name) = store::blacklist_name(url, string(meta, "title"))
            {
                for entry in hit.remove() {
                    titles.insert(entry.to_owned(), name.to_owned());
                }
            }
        }
        titles
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::App;

    #[test]
    fn blacklist_labels_match_only_canonical_page_urls_and_keep_the_exact_rule() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let mut e = app.inner.lock();
        let short = "https://youtu.be/abcdef12345?si=xx";
        let long = "https://music.youtube.com/watch?v=abcdef12345";
        let other = "https://example.test/track?id=2";
        let queued = "https://soundcloud.com/artist/song";
        e.s["blacklist"] = json!([
            short,
            long,
            queued,
            other,
            "word*",
            "https://example.test/unknown"
        ]);
        let pid = e.lib.active.clone();
        e.lib.add(
            &pid,
            vec![
                json!({"url":"https://example.test/track?id=1","title":"Wrong"}),
                json!({"url":"https://youtube.com/watch?v=abcdef12345","title":"Library"}),
            ],
        );
        let item = e.entry(
            Origin::Manual,
            json!({"url":"https://soundcloud.com/artist/song?utm_source=x","title":"Queued"}),
            "".into(),
        );
        e.orders.push_back(item);
        e.log
            .push_back(json!({"url":other,"title":"Previous","oid":"private","user":"viewer"}));
        assert_eq!(
            e.blacklist_titles(),
            HashMap::from([
                (short.into(), "Library".into()),
                (long.into(), "Library".into()),
                (queued.into(), "Queued".into()),
                (other.into(), "Previous".into()),
            ])
        );
        e.current = Some(e.entry(
            Origin::Manual,
            json!({"url":long,"title":"Playing"}),
            "".into(),
        ));
        assert_eq!(e.blacklist_title(short).as_deref(), Some("Playing"));
        assert_eq!(e.blacklist_title("word*"), None);
        assert_eq!(e.blacklist_title("https://example.test/track?id=3"), None);
    }

    #[test]
    fn blacklist_labels_survive_restart_and_omit_untrusted_or_removed_entries() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let page = "https://youtu.be/abcdef12345";
        {
            let mut e = app.inner.lock();
            e.s["blacklist"] = json!([page, "word*"]);
            for name in [
                " ",
                page,
                "youtu.be/abcdef12345",
                "https://cdn.test/play?token=x",
            ] {
                assert!(!store::set_blacklist_title(&mut e.s, page, Some(name)));
            }
            assert!(!store::set_blacklist_title(
                &mut e.s,
                "word*",
                Some("Not a link")
            ));
            let item = e.entry(
                Origin::Manual,
                json!({"url":page,"title":"  Song  "}),
                String::new(),
            );
            let cmd = json!({"cmd":"ban","instance":e.instance,"eid":item.id});
            e.current = Some(item);
            // A file cannot serve as the folder for a settings write.
            e.dir = dir.path().join("player.json");
            assert!(e.command(&cmd).unwrap()["error"].is_string());
            assert_eq!(e.s["blacklist_titles"], json!({}));
            assert!(e.current.is_some());
            e.dir = dir.path().into();
            assert!(e.command(&cmd).unwrap()["error"].is_null());
            assert_eq!(e.s["blacklist"], json!([page, "word*"]));
            assert!(!store::set_blacklist_title(&mut e.s, page, Some("Song")));
        }
        let (reopened, _) = App::new(dir.path());
        let mut e = reopened.inner.lock();
        assert_eq!(e.blacklist_titles()[page], "Song");
        e.s["blacklist"] = json!(["word*"]);
        assert!(store::set_blacklist_title(&mut e.s, page, None));
        assert!(!store::set_blacklist_title(
            &mut e.s,
            page,
            Some("Late result")
        ));
        assert!(e.blacklist_titles().is_empty());
        assert_eq!(e.s["blacklist_titles"], json!({}));
    }
}
