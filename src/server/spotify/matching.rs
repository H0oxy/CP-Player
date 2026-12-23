//! Match public YouTube search results without using Spotify as an audio source.
use super::{api::Song, text};
use crate::{music, store};
use serde_json::Value;

fn normalized(input: &str) -> String {
    input
        .to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn phrase(haystack: &str, needle: &str) -> bool {
    !needle.is_empty()
        && haystack.match_indices(needle).any(|(i, _)| {
            (i == 0 || haystack.as_bytes()[i - 1] == b' ')
                && matches!(haystack.as_bytes().get(i + needle.len()), None | Some(b' '))
        })
}

fn score(song: &Song, hit: &Value) -> Option<i32> {
    let duration = hit["duration"].as_f64()?;
    let delta = (duration - song.seconds).abs();
    if duration <= 0. || song.seconds <= 0. || delta > (song.seconds * 0.045).clamp(3., 12.) {
        return None;
    }
    let artist = normalized(song.artists.first()?);
    let name = normalized(&song.title);
    let title = normalized(text(&hit["title"]));
    let channel = normalized(text(&hit["artist"]));
    // A featured artist can be present in credits but missing from a Topic title.
    let main = [" feat ", " ft ", " featuring "]
        .iter()
        .find_map(|sep| name.split_once(sep).map(|(main, _)| main))
        .unwrap_or(&name);
    if artist.is_empty() || !phrase(&title, main) {
        return None;
    }
    let uploader = channel
        .trim_end_matches(" topic")
        .trim_end_matches("vevo")
        .trim();
    let own = uploader == artist
        || (!uploader.is_empty() && uploader.replace(' ', "") == artist.replace(' ', ""));
    // The title "Love" does not independently confirm an artist named Love.
    let credit = title.replacen(main, " ", 1);
    if !own && !phrase(&credit, &artist) && !phrase(&channel, &artist) {
        return None;
    }
    let requested = format!("{name} {}", normalized(&song.artists.join(" ")));
    let offered = format!("{title} {channel}");
    // Compare editions in both directions. Do not silently substitute the
    // studio release when the requested recording is a remix or live take.
    for marker in [
        "cover",
        "кавер",
        "karaoke",
        "караоке",
        "instrumental",
        "минус",
        "remix",
        "ремикс",
        "mashup",
        "mash up",
        "nightcore",
        "slowed",
        "reverb",
        "sped up",
        "speed up",
        "live",
        "концерт",
        "acoustic",
        "акустика",
        "extended",
        "8d",
        "bootleg",
        "edit",
        "pitch",
        "тональность",
    ] {
        if phrase(&requested, marker) != phrase(&offered, marker) {
            return None;
        }
    }
    // A phrase match by itself would accept "Love Story" for "Love" by the
    // same artist. Allow common upload labels and credit separators, not
    // arbitrary extra song words or another remixer's name.
    let extras = title
        .split_whitespace()
        .filter(|word| {
            !phrase(&requested, word)
                && !matches!(
                    *word,
                    "official"
                        | "audio"
                        | "video"
                        | "music"
                        | "lyrics"
                        | "lyric"
                        | "visualizer"
                        | "mv"
                        | "hd"
                        | "hq"
                        | "4k"
                        | "full"
                        | "version"
                        | "feat"
                        | "ft"
                        | "featuring"
                        | "with"
                        | "x"
                        | "клип"
                        | "официальный"
                        | "аудио"
                        | "премьера"
                        | "текст"
                        | "песни"
                        | "трек"
                        | "видео"
                        | "клипа"
                )
                && !word
                    .parse::<u16>()
                    .is_ok_and(|y| (1900..=2100).contains(&y))
        })
        .count();
    if extras > usize::from(own && main.split_whitespace().count() >= 4) {
        return None;
    }
    let guests = song
        .artists
        .iter()
        .skip(1)
        .take(4)
        .filter(|a| phrase(&offered, &normalized(a)))
        .count() as i32;
    Some(
        16 * i32::from(own)
            + 6 * i32::from(channel.ends_with(" topic"))
            + 5 * i32::from(phrase(&title, &name))
            + 3 * i32::from(phrase(&title, "official audio"))
            + 3 * guests
            - (delta * 3.).round() as i32,
    )
}

pub(super) fn best(song: &Song, hits: Vec<Value>, route: &Value) -> Option<Value> {
    // Keep YouTube's ordering on ties and persist only the matched recording's
    // own metadata, including its measured length for the transition planner.
    hits.into_iter()
        .rev()
        .filter_map(|hit| {
            let url = text(&hit["url"]);
            if music::allow(url, route).is_err() || !store::url_key(url).starts_with("yt:") {
                return None;
            }
            Some((score(song, &hit)?, hit))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, hit)| hit)
}

pub(super) async fn lookup(song: Song, route: &Value) -> Result<Option<Value>, String> {
    let artists = song
        .artists
        .iter()
        .take(3)
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    let query = format!("ytsearch5:{artists} {} audio", song.title);
    let search = music::listing(&query, text(&route["music_proxy"]), false);
    let (_, hits, _, _) = tokio::time::timeout(std::time::Duration::from_secs(32), search)
        .await
        .map_err(|_| {
            crate::i18n::text(
                "YouTube не ответил вовремя. Проверьте соединение и прокси для музыки",
                "YouTube timed out. Check your connection and music proxy.",
            )
        })?
        .map_err(|err| err.to_string())?;
    Ok(best(&song, hits, route))
}
