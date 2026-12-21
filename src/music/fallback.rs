//! Match an unavailable YouTube recording to a playable SoundCloud release.
use super::{Track, allow, check, extract, host, http, live, metadata, one, parse_track, string};
use crate::store;
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{sync::LazyLock, time::Duration};
use tokio::time::timeout;

pub fn youtube(page: &str) -> bool {
    let domain = host(page);
    matches!(domain.as_str(), "youtube.com" | "youtu.be") || domain.ends_with(".youtube.com")
}

pub fn enabled(settings: &Value) -> bool {
    allow("https://soundcloud.com", settings).is_ok()
}

fn clean(text: &str) -> String {
    static LABELS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)[(\[]\s*(?:official\s+)?",
            r"(?:lyrics?|lyric video|audio|music video|video|visualizer|hd|4k)\s*[\])]|\s*-\s*topic$"
        )).unwrap()
    });
    LABELS
        .replace_all(text, " ")
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn terms(meta: &Value) -> String {
    let title = string(meta, "title");
    let artist = clean(string(meta, "artist"));
    let name = clean(title);
    if artist.is_empty()
        || [" – ", " — ", " - "].iter().any(|s| title.contains(s))
        || name.starts_with(&format!("{artist} "))
    {
        name
    } else {
        format!("{artist} {name}")
    }
}

fn matches_song(wanted: &str, seconds: f64, info: &Value) -> bool {
    let duration = info["duration"].as_f64().unwrap_or_default();
    if duration <= 0.
        || (seconds > 0. && (duration - seconds).abs() > (seconds * 0.05).clamp(3., 12.))
    {
        return false;
    }
    let candidate = metadata(info);
    let artist = clean(string(&candidate, "artist"));
    let title = clean(string(&candidate, "title"));
    let full_title = clean(string(info, "title"));
    if artist.is_empty() || title.is_empty() || live(info) {
        return false;
    }
    // Never strip edition markers. SoundCloud can put "remix" in title
    // while publishing the original song name in track.
    let same = |name: &str| name == wanted || format!("{artist} {name}") == wanted;
    same(&title)
        && (full_title.is_empty() || same(&full_title))
        && wanted.starts_with(&format!("{artist} "))
}

fn validate(meta: &Value, settings: &Value, order: bool) -> Result<()> {
    let url = string(meta, "url");
    ensure!(
        host(url) == "soundcloud.com",
        crate::i18n::text("неверный адрес SoundCloud", "invalid SoundCloud URL")
    );
    allow(url, settings)?;
    if order {
        let mut info = meta.clone();
        info["webpage_url"] = json!(url);
        check(&info, settings)?;
    }
    if let Some(reason) = store::banned(settings, meta) {
        bail!(reason);
    }
    Ok(())
}

pub fn recheck(track: &Track, settings: &Value, order: bool) -> Result<()> {
    validate(&track.meta, settings, order)
}

fn playable(
    info: &Value,
    wanted: &str,
    seconds: f64,
    settings: &Value,
    order: bool,
) -> Option<Track> {
    if !matches_song(wanted, seconds, info)
        || ["format_id", "format_note"]
            .iter()
            .any(|k| string(info, k).to_lowercase().contains("preview"))
        || info["is_drm"] == true
        || info["has_drm"] == true
    {
        return None;
    }
    let track = parse_track(info, string(settings, "music_proxy")).ok()?;
    recheck(&track, settings, order).ok()?;
    Some(track)
}

async fn search(original: &Value, settings: &Value, order: bool) -> Result<Track> {
    let proxy = string(settings, "music_proxy");
    let wanted = terms(original);
    ensure!(
        wanted.split_whitespace().count() >= 2 && wanted.len() <= 300,
        crate::i18n::text(
            "не хватает данных для поиска на SoundCloud",
            "not enough information to search SoundCloud"
        )
    );
    let seconds = original["duration"].as_f64().unwrap_or_default();
    let results = extract(&format!("scsearch5:{wanted}"), proxy, &["--flat-playlist"]).await?;
    let candidates = results["entries"].as_array().context(crate::i18n::text(
        "SoundCloud не вернул результаты",
        "SoundCloud returned no results",
    ))?;
    for candidate in candidates
        .iter()
        .filter(|v| matches_song(&wanted, seconds, v))
        .take(2)
    {
        let page = string(candidate, "webpage_url");
        if !http(page)
            || host(page) != "soundcloud.com"
            || store::banned(settings, &metadata(candidate)).is_some()
        {
            continue;
        }
        let Ok(info) = one(page, proxy, false).await else {
            continue;
        };
        if let Some(track) = playable(&info, &wanted, seconds, settings, order) {
            return Ok(track);
        }
    }
    bail!(crate::i18n::text(
        "на SoundCloud нет подходящей доступной записи",
        "no matching recording available on SoundCloud"
    ))
}

pub async fn find(original: &Value, settings: &Value, order: bool) -> Result<Track> {
    ensure!(
        enabled(settings),
        crate::i18n::text("SoundCloud отключён", "SoundCloud is disabled")
    );
    if let Some(reason) = store::banned(settings, original) {
        bail!(reason);
    }
    timeout(Duration::from_secs(18), search(original, settings, order))
        .await
        .context(crate::i18n::text(
            "SoundCloud не ответил вовремя",
            "SoundCloud timed out",
        ))?
}

fn video_page(query: &str) -> Option<String> {
    let key = store::url_key(query);
    let id = key.strip_prefix("yt:")?;
    Some(format!("https://www.youtube.com/watch?v={id}"))
}

async fn oembed(page: &str, proxy: &str, limit: Duration) -> Result<Value> {
    let mut client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(limit);
    if !proxy.is_empty() {
        client = client.proxy(reqwest::Proxy::all(proxy)?);
    }
    let endpoint = if page.starts_with("https://soundcloud.com/") {
        "https://soundcloud.com/oembed"
    } else {
        "https://www.youtube.com/oembed"
    };
    Ok(client
        .build()?
        .get(endpoint)
        .query(&[("url", page), ("format", "json")])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}

// Only send the public identifier to its provider. In particular, SoundCloud
// private share links have a third path component or a secret_token parameter.
pub(super) fn public_page(page: &str) -> Option<String> {
    if page.len() > 4096 || page.contains(['\\', '\r', '\n', '\t']) {
        return None;
    }
    let url = url::Url::parse(page)
        .or_else(|_| url::Url::parse(&format!("https://{page}")))
        .ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url
            .query_pairs()
            .any(|(key, _)| key.eq_ignore_ascii_case("secret_token"))
    {
        return None;
    }
    match url.host_str()? {
        "soundcloud.com" | "www.soundcloud.com" | "m.soundcloud.com" => {
            let path = url.path().strip_prefix('/')?.trim_end_matches('/');
            let (artist, slug) = path.split_once('/')?;
            if [artist, slug].iter().any(|s| {
                s.is_empty()
                    || !s
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            }) || matches!(
                artist,
                "discover" | "search" | "stations" | "you" | "charts"
            ) || matches!(
                slug,
                "sets"
                    | "tracks"
                    | "albums"
                    | "reposts"
                    | "likes"
                    | "popular-tracks"
                    | "followers"
                    | "following"
            ) {
                return None;
            }
            Some(format!("https://soundcloud.com/{path}"))
        }
        _ => video_page(url.as_str()),
    }
}

fn title(info: &Value, soundcloud: bool) -> Option<String> {
    let mut title = string(info, "title").trim();
    if soundcloud {
        let author = string(info, "author_name").trim();
        if !author.is_empty()
            && let Some(song) = title.strip_suffix(&format!(" by {author}"))
        {
            title = song.trim();
        }
    }
    (!title.is_empty()).then(|| title.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub async fn blocked_title(page: &str, proxy: &str) -> Option<String> {
    let page = public_page(page)?;
    let info = oembed(&page, proxy, Duration::from_secs(3)).await.ok()?;
    title(&info, page.starts_with("https://soundcloud.com/"))
}

// A blocked direct order may have only a video ID. Ask YouTube for the
// public title before searching. Never use an opaque ID as a song name.
pub async fn order_meta(query: &str, proxy: &str) -> Result<Value> {
    if let Some(name) = query.strip_prefix("ytsearch1:") {
        return Ok(json!({"title":name}));
    }
    let page = video_page(query).context(crate::i18n::text(
        "неизвестно название видео",
        "unknown video title",
    ))?;
    let info = oembed(&page, proxy, Duration::from_secs(4)).await?;
    ensure!(
        !string(&info, "title").is_empty(),
        crate::i18n::text("неизвестно название видео", "unknown video title")
    );
    Ok(json!({"title":info["title"],"artist":info["author_name"],"url":query}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_titles_use_only_a_canonical_track_page() {
        let youtube = "https://www.youtube.com/watch?v=jirQpN2wr9A";
        for page in [
            "youtu.be/jirQpN2wr9A?si=sharing",
            "https://music.youtube.com/watch?list=RD&v=jirQpN2wr9A#t=23",
            "https://www.youtube.com/shorts/jirQpN2wr9A",
        ] {
            assert_eq!(public_page(page).as_deref(), Some(youtube));
        }
        assert_eq!(
            public_page("http://m.soundcloud.com/forss/flickermood/?utm_source=abc#t=1").as_deref(),
            Some("https://soundcloud.com/forss/flickermood")
        );
        for page in [
            "not a link",
            "yt:jirQpN2wr9A",
            "ytsearch1:track",
            "https://youtube.com/watch?v=short",
            "https://youtube.com.evil.example/watch?v=jirQpN2wr9A",
            "https://user:password@youtu.be/jirQpN2wr9A",
            "file://soundcloud.com/user/song",
            "http://127.0.0.1/user/song",
            "https://soundcloud.com:8080/user/song",
            "https://on.soundcloud.com/private",
            "https://soundcloud.com/user/sets",
            "https://soundcloud.com/user/title/s-abcdef",
            "https://soundcloud.com/user/title%2Fs-abcdef",
            "https://soundcloud.com/user/title?secret_token=redacted",
        ] {
            assert_eq!(public_page(page), None, "{page}");
        }
    }

    #[test]
    fn public_titles_remove_only_the_soundcloud_author_suffix() {
        let info = json!({"title":"  Written by Us by Forss ", "author_name":"Forss"});
        assert_eq!(title(&info, true).as_deref(), Some("Written by Us"));
        assert_eq!(
            title(&info, false).as_deref(),
            Some("Written by Us by Forss")
        );
        assert_eq!(title(&json!({"title":"  "}), true), None);
        assert_eq!(title(&json!({"error":"private"}), false), None);
    }

    fn result() -> Value {
        json!({"title":"Folded","track":"Folded","artist":"Kehlani","duration":238.2,
            "webpage_url":"https://soundcloud.com/artist/folded", "url":"https://snd.example/audio",
            "vcodec":"none","acodec":"mp3","view_count":530,"like_count":74})
    }

    #[test]
    fn matches_the_recording_and_rejects_other_versions() {
        let wanted =
            terms(&json!({"title":"Kehlani - Folded (Lyrics)", "artist":"Lyrics Channel"}));
        assert_eq!(wanted, "kehlani folded");
        assert_eq!(
            wanted,
            terms(&json!({"title":"Folded [Official Audio]","artist":"Kehlani - Topic"}))
        );
        let s = json!({"music_sites":["soundcloud.com"]});
        assert!(playable(&result(), &wanted, 239., &s, true).is_some());
        for (k, v) in [
            ("title", json!("Folded (Acapella)")),
            ("title", json!("Folded - Remix")),
            ("artist", json!("Someone Else")),
            ("duration", json!(30.)),
            ("webpage_url", json!("https://soundcloud.com.example/fake")),
            ("is_live", json!(true)),
            ("has_drm", json!(true)),
            ("format_id", json!("preview_mp3")),
        ] {
            let mut other = result();
            other[k] = v;
            assert!(
                playable(&other, &wanted, 239., &s, true).is_none(),
                "{other}"
            );
        }
    }

    #[test]
    fn fallback_obeys_policy_for_the_actual_soundcloud_track() {
        let s = json!({"music_sites":["youtube.com","soundcloud.com"]});
        assert!(youtube("https://music.youtube.com/watch?v=abcdefghijk"));
        assert!(!youtube("https://notyoutube.com/watch?v=abcdefghijk"));
        for (k, v) in [
            ("music_sites", json!(["youtube.com"])),
            ("music_max_minutes", json!(3)),
            ("music_min_views", json!(1000)),
            ("music_min_likes", json!(75)),
            ("blacklist", json!(["Folded"])),
            ("blacklist", json!(["https://soundcloud.com/artist/folded"])),
        ] {
            let mut changed = s.clone();
            changed[k] = v;
            assert!(
                playable(&result(), "kehlani folded", 238., &changed, true).is_none(),
                "{changed}"
            );
        }
    }
}
