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
    ensure!(host(url) == "soundcloud.com", "неверный адрес SoundCloud");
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
        "не хватает данных для поиска на SoundCloud"
    );
    let seconds = original["duration"].as_f64().unwrap_or_default();
    let results = extract(&format!("scsearch5:{wanted}"), proxy, &["--flat-playlist"]).await?;
    let candidates = results["entries"]
        .as_array()
        .context("SoundCloud не вернул результаты")?;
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
    bail!("на SoundCloud нет подходящей доступной записи")
}

pub async fn find(original: &Value, settings: &Value, order: bool) -> Result<Track> {
    ensure!(enabled(settings), "SoundCloud отключён");
    if let Some(reason) = store::banned(settings, original) {
        bail!(reason);
    }
    timeout(Duration::from_secs(18), search(original, settings, order))
        .await
        .context("SoundCloud не ответил вовремя")?
}

// A blocked direct order may have only a video ID. Ask YouTube for the
// public title before searching. Never use an opaque ID as a song name.
pub async fn order_meta(query: &str, proxy: &str) -> Result<Value> {
    if let Some(name) = query.strip_prefix("ytsearch1:") {
        return Ok(json!({"title":name}));
    }
    let key = store::url_key(query);
    let id = key
        .strip_prefix("yt:")
        .context("неизвестно название видео")?;
    let mut client = reqwest::Client::builder().timeout(Duration::from_secs(4));
    if !proxy.is_empty() {
        client = client.proxy(reqwest::Proxy::all(proxy)?);
    }
    let page = format!("https://www.youtube.com/watch?v={id}");
    let info: Value = client
        .build()?
        .get("https://www.youtube.com/oembed")
        .query(&[("url", page.as_str()), ("format", "json")])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        !string(&info, "title").is_empty(),
        "неизвестно название видео"
    );
    Ok(json!({"title":info["title"],"artist":info["author_name"],"url":query}))
}

#[cfg(test)]
mod tests {
    use super::*;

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
