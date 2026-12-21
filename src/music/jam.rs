//! Public, track-specific mixes. Never forward a share token or a playlist ID.
use super::{allow, extract, fallback::public_page, live, metadata, string};
use crate::{i18n::text, store::url_key};
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::HashSet;

pub fn seed(url: &str, settings: &Value) -> Result<String> {
    let page = public_page(url).context(text(
        "Джем доступен для публичных треков YouTube и SoundCloud",
        "Jam is available for public YouTube and SoundCloud tracks.",
    ))?;
    allow(&page, settings)?;
    Ok(page)
}

fn tracks(info: &Value, page: &str) -> Vec<Value> {
    let mut seen = HashSet::from([page.to_owned()]);
    info["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .take(20)
        .filter(|item| !live(item) && !string(item, "title").is_empty())
        .filter_map(|item| {
            let mut track = metadata(item);
            let url = public_page(string(&track, "url"))?;
            if !seen.insert(url.clone()) {
                return None;
            }
            track["url"] = url.into();
            Some(track)
        })
        .collect()
}

pub async fn related(page: &str, proxy: &str) -> Result<Vec<Value>> {
    let key = url_key(page);
    let mixes = match key.strip_prefix("yt:") {
        Some(id) => vec![
            format!("{page}&list=RD{id}"),
            // Some anonymous mixes contain just their seed.
            format!("{page}&list=RDAMVM{id}"),
        ],
        None => vec![format!("{page}/recommended")],
    };
    for mix in mixes {
        let info = extract(
            &mix,
            proxy,
            &["--flat-playlist", "--yes-playlist", "--playlist-end", "20"],
        )
        .await?;
        let items = tracks(&info, page);
        if !items.is_empty() {
            return Ok(items);
        }
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        let rows = tracks(
            &json!({"entries":[
                {"title":"Seed","url":"https://music.youtube.com/watch?v=abcdefghijk"},
                {"title":"Live","url":"https://youtu.be/abcdefghijx","is_live":true},
                {"title":"One","url":"https://youtu.be/abcdefghijy?list=RDabc","duration":45},
                {"title":"Again","url":"https://www.youtube.com/watch?v=abcdefghijy"},
                {"title":"Other","url":"https://other.invalid/example"},
                {"title":"Two","url":sc},null
            ]}),
            &page,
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
