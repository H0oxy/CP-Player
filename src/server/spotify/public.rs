//! Metadata displayed in one user-selected public Spotify embed.
//! Never send credentials, load media URLs, execute scripts or follow links.
use super::{
    api::{Playlist, Song},
    source, valid_id,
};
use crate::i18n::text;
use serde_json::Value;
use std::time::Duration;

const LIMIT: usize = 4 * 1024 * 1024;

fn unavailable() -> String {
    text("Публичная карточка Spotify недоступна. Проверьте ссылку или подключите аккаунт для доступа к плейлисту.",
        "The public Spotify embed is unavailable. Check your link or connect an account to access the playlist.").into()
}

pub(super) async fn read(kind: &str, id: &str) -> Result<Playlist, String> {
    if !matches!(kind, "track" | "playlist" | "album") || !valid_id(id) {
        return Err(unavailable());
    }
    let offline = |_| {
        text(
            "Не удалось загрузить открытую ссылку Spotify. Проверьте соединение.",
            "Could not load the public Spotify link. Check your connection.",
        )
        .to_owned()
    };
    let mut res = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(offline)?
        .get(format!("https://open.spotify.com/embed/{kind}/{id}"))
        .send()
        .await
        .map_err(offline)?;
    if !res.status().is_success() || res.content_length().is_some_and(|n| n > LIMIT as u64) {
        return Err(unavailable());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(offline)? {
        if bytes.len() + chunk.len() > LIMIT {
            return Err(unavailable());
        }
        bytes.extend_from_slice(&chunk);
    }
    parse(
        std::str::from_utf8(&bytes).map_err(|_| unavailable())?,
        kind,
        id,
    )
    .ok_or_else(unavailable)
}

fn parse(html: &str, kind: &str, id: &str) -> Option<Playlist> {
    let (_, tag) = html.split_once(r#"id="__NEXT_DATA__""#)?;
    let (_, contents) = tag.split_once('>')?;
    let (data, _) = contents.split_once("</script>")?;
    let data: Value = serde_json::from_str(data).ok()?;
    let entity = data.pointer("/props/pageProps/state/data/entity")?;
    if entity["type"] != kind || entity["id"] != id {
        return None;
    }
    let title = entity["name"].as_str()?.trim().to_owned();
    let rows = if kind == "track" {
        std::slice::from_ref(entity)
    } else {
        entity["trackList"].as_array()?.as_slice()
    };
    let songs: Vec<_> = rows
        .iter()
        .take(super::api::MAX_ITEMS)
        .filter_map(song)
        .collect();
    if songs.is_empty() || title.is_empty() {
        return None;
    }
    Some(Playlist {
        title,
        skipped: rows.len() - songs.len(),
        songs,
    })
}

fn song(v: &Value) -> Option<Song> {
    let (kind, id) = source(v["uri"].as_str()?)?;
    let title = v["title"].as_str()?.trim();
    let duration = v["duration"].as_u64()?;
    let artists: Vec<_> = if let Some(rows) = v["artists"].as_array() {
        rows.iter()
            .filter_map(|row| row["name"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        v["subtitle"]
            .as_str()?
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };
    if kind != "track" || title.is_empty() || artists.is_empty() || duration == 0 {
        return None;
    }
    Some(Song {
        id,
        title: title.into(),
        artists,
        seconds: duration as f64 / 1000.,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn card(v: Value) -> String {
        let data = json!({"props":{"pageProps":{"state":{"data":{"entity":v}}}}});
        format!(r#"<script id="__NEXT_DATA__" type="application/json">{data}</script>"#)
    }

    #[test]
    fn public_links_verify_identity_and_skip_unavailable_rows() {
        let id = "4cOdK2wGLETKBW3PvgPWqT";
        let mut row = json!({"id":id,"type":"track","name":"Rain","title":"Rain",
            "artists":[{"name":"Sky"}],"uri":format!("spotify:track:{id}"),"duration":92150});
        let one = parse(&card(row.clone()), "track", id).unwrap();
        assert_eq!(one.songs[0].seconds, 92.15);
        assert!(parse(&card(row.clone()), "album", id).is_none());
        row["artists"] = Value::Null;
        row["subtitle"] = json!("Sky, Alice");
        let list = card(
            json!({"id":id,"type":"playlist","name":"Hello","trackList":[null,row,{"uri":"spotify:local:secret"}]}),
        );
        let p = parse(&list, "playlist", id).unwrap();
        assert_eq!(p.skipped, 2);
        assert_eq!(p.songs[0].artists, ["Sky", "Alice"]);
        assert!(parse(&list, "playlist", "another").is_none());
        assert!(parse("unavailable", "playlist", id).is_none());
    }

    #[tokio::test]
    #[ignore = "Live public Spotify embeds, no account, metadata only"]
    async fn three_public_link_types() {
        for (kind, id) in [
            ("track", "4cOdK2wGLETKBW3PvgPWqT"),
            ("album", "4aawyAB9vmqN3uQ7FjRGTy"),
            ("playlist", "37i9dQZF1DXcBWIGoYBM5M"),
        ] {
            let p = read(kind, id).await.unwrap();
            eprintln!("{kind}: {} visible tracks", p.songs.len());
            assert!(!p.songs.is_empty());
        }
    }
}
