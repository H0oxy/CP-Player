//! Public, track-specific mixes. Never forward a share token or a playlist ID.
use super::{allow, extract, fallback::public_page, live, metadata, string};
use crate::{i18n::text, store::url_key};
use anyhow::{Context, Result};
use serde_json::Value;
use std::{collections::HashSet, time::Duration};
use tokio::time::{Instant, timeout_at};

pub const DISPLAY_LIMIT: usize = 50;
// Leave room for the server to exclude songs on the blocklist.
const CANDIDATES: usize = 80;

pub fn seed(url: &str, settings: &Value) -> Result<String> {
    let page = public_page(url).context(text(
        "Джем доступен для публичных треков YouTube и SoundCloud",
        "Jam is available for public YouTube and SoundCloud tracks.",
    ))?;
    allow(&page, settings)?;
    Ok(page)
}

fn append(info: &Value, songs: &mut Vec<Value>, seen: &mut HashSet<String>) {
    let rows = info["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .take(CANDIDATES)
        .filter(|item| !live(item) && !string(item, "title").is_empty())
        .filter_map(|item| {
            let mut track = metadata(item);
            let url = public_page(string(&track, "url"))?;
            if !seen.insert(url.clone()) {
                return None;
            }
            track["url"] = url.into();
            Some(track)
        });
    songs.extend(rows.take(CANDIDATES - songs.len()));
}

pub async fn related(page: &str, proxy: &str) -> Result<Vec<Value>> {
    let limit = CANDIDATES.to_string();
    let options = [
        "--flat-playlist",
        "--yes-playlist",
        "--playlist-end",
        &limit,
    ];
    // Leave time for the server to return the first batch before its timeout.
    let deadline = Instant::now() + Duration::from_secs(30);
    collect(page, deadline, |url| async move {
        extract(&url, proxy, &options).await
    })
    .await
}

async fn collect<F: Future<Output = Result<Value>> + Send>(
    page: &str,
    deadline: Instant,
    mut fetch: impl FnMut(String) -> F,
) -> Result<Vec<Value>> {
    let key = url_key(page);
    let youtube = key.strip_prefix("yt:");
    let mix = match youtube {
        Some(id) => format!("{page}&list=RD{id}"),
        None => format!("{page}/recommended"),
    };
    let mut songs = Vec::new();
    let mut seen = HashSet::from([page.to_owned()]);
    append(&fetch(mix).await?, &mut songs, &mut seen);
    if songs.len() >= DISPLAY_LIMIT || Instant::now() >= deadline {
        return Ok(songs);
    }

    // Keep the provider's ranking first. Try at most one more mix: the
    // same seed's music mix, or the top public SoundCloud recommendation.
    let extra = match youtube {
        Some(id) => format!("{page}&list=RDAMVM{id}"),
        None => {
            let Some(top) = songs
                .iter()
                .map(|t| string(t, "url"))
                .find(|url| url.starts_with("https://soundcloud.com/"))
            else {
                return Ok(songs);
            };
            format!("{top}/recommended")
        }
    };
    if songs.is_empty() {
        // Some anonymous YouTube mixes contain only the seed.
        append(&fetch(extra).await?, &mut songs, &mut seen);
    } else {
        let end = deadline.min(Instant::now() + Duration::from_secs(10));
        if let Ok(Ok(info)) = timeout_at(end, fetch(extra)).await {
            append(&info, &mut songs, &mut seen);
        }
    }
    Ok(songs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const VIDEO: &str = "https://www.youtube.com/watch?v=abcdefghijk";

    fn videos(ids: std::ops::Range<usize>) -> Value {
        let rows: Vec<_> = ids
            .map(
                |i| json!({"title":format!("Song {i}"), "url":format!("https://youtu.be/{i:011}")}),
            )
            .collect();
        json!({"entries":rows})
    }

    #[tokio::test]
    async fn long_mix_uses_one_request_and_leaves_spares_for_filtering() {
        let deadline = Instant::now() + Duration::from_secs(30);
        let rows = collect(VIDEO, deadline, |url| async move {
            assert_eq!(url, format!("{VIDEO}&list=RDabcdefghijk"));
            Ok(videos(0..100))
        })
        .await
        .unwrap();
        assert_eq!(rows.len(), CANDIDATES);
        assert_eq!(rows[79]["title"], "Song 79");
    }

    #[tokio::test]
    async fn short_youtube_mixes_keep_first_ranking_and_skip_overlaps() {
        for count in [0, 10, 25] {
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut calls = Vec::new();
            let rows = collect(VIDEO, deadline, |url| {
                calls.push(url);
                std::future::ready(if calls.len() == 1 {
                    Ok(videos(0..count))
                } else {
                    Ok(videos(count.saturating_sub(2)..count + 78))
                })
            })
            .await
            .unwrap();
            assert_eq!(
                calls,
                [
                    format!("{VIDEO}&list=RDabcdefghijk"),
                    format!("{VIDEO}&list=RDAMVMabcdefghijk")
                ]
            );
            assert_eq!(rows.len(), CANDIDATES.min(count + 78));
            for (i, row) in rows.iter().enumerate() {
                assert_eq!(row["title"], format!("Song {i}"));
            }
        }
    }

    #[tokio::test]
    async fn soundcloud_expands_only_the_first_public_result_once() {
        let page = "https://soundcloud.com/band/seed";
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut calls = Vec::new();
        let rows = collect(page, deadline, |url| {
            calls.push(url);
            std::future::ready(if calls.len() == 1 {
                Ok(json!({"entries":[
                    {"title":"Private","url":"https://soundcloud.com/band/private?secret_token=x"},
                    {"title":"First","url":"https://soundcloud.com/band/song?utm_source=x"}
                ]}))
            } else {
                Ok(json!({"entries":[
                    {"title":"Seed","url":page},
                    {"title":"Duplicate","url":"https://soundcloud.com/band/song"},
                    {"title":"New","url":"https://soundcloud.com/band/new"}
                ]}))
            })
        })
        .await
        .unwrap();
        assert_eq!(
            calls,
            [
                format!("{page}/recommended"),
                "https://soundcloud.com/band/song/recommended".to_owned()
            ]
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["title"], "New");
    }

    #[tokio::test]
    async fn optional_mix_errors_and_timeouts_keep_the_first_songs() {
        for stall in [false, true] {
            let deadline = Instant::now() + Duration::from_millis(50);
            let rows = collect(VIDEO, deadline, |url| async move {
                if !url.contains("RDAMVM") {
                    return Ok(videos(0..12));
                }
                if stall {
                    std::future::pending::<()>().await;
                }
                anyhow::bail!("unavailable")
            })
            .await
            .unwrap();
            assert_eq!(rows.len(), 12);
        }
    }

    #[test]
    fn canonical_public_seeds_and_distinct_public_songs_only() {
        let settings = json!({"music_sites":["youtube.com","soundcloud.com"]});
        let page = seed("https://youtu.be/abcdefghijk?list=PLold", &settings).unwrap();
        assert_eq!(page, "https://www.youtube.com/watch?v=abcdefghijk");
        let sc = "https://soundcloud.com/band/song";
        assert_eq!(
            seed(&format!("{sc}?utm_source=test"), &settings).unwrap(),
            sc
        );
        for invalid in [
            format!("{sc}/private"),
            format!("{sc}?secret_token=x"),
            "file:///test".into(),
        ] {
            assert!(seed(&invalid, &settings).is_err());
        }
        assert!(seed(&page, &json!({"music_sites":["soundcloud.com"]})).is_err());
        let mut rows = Vec::new();
        append(
            &json!({"entries":[
                {"title":"Seed","url":"https://music.youtube.com/watch?v=abcdefghijk"},
                {"title":"Live","url":"https://youtu.be/abcdefghijx","is_live":true},
                {"title":"One","url":"https://youtu.be/abcdefghijy?list=RDabc","duration":45},
                {"title":"Again","url":"https://www.youtube.com/watch?v=abcdefghijy"},
                {"title":"Other","url":"https://other.invalid/example"},
                {"title":"Two","url":sc},null
            ]}),
            &mut rows,
            &mut HashSet::from([page]),
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0]["url"],
            "https://www.youtube.com/watch?v=abcdefghijy"
        );
        assert_eq!(rows[0]["duration"], 45.);
        assert_eq!(rows[1]["title"], "Two");
    }
}
