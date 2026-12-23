//! Personal Spotify Web API. Only catalog metadata crosses this boundary.
use super::valid_id;
use crate::i18n::text;
use reqwest::StatusCode;
use serde::Serialize;
use serde_json::Value;

mod authorization;
#[cfg(test)]
mod tests;

pub(super) use authorization::Api;

#[derive(Clone, Debug, Serialize)]
pub(super) struct Song {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub seconds: f64,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Playlist {
    pub title: String,
    pub songs: Vec<Song>,
    pub skipped: usize,
}

fn unavailable() -> String {
    text(
        "Не удалось связаться со Spotify. Попробуйте позже.",
        "Could not reach Spotify. Try again later.",
    )
    .into()
}

fn malformed() -> String {
    text(
        "Неполный ответ Spotify. Попробуйте ещё раз.",
        "Incomplete Spotify response. Try again.",
    )
    .into()
}

fn failed(response: &reqwest::Response) -> String {
    match response.status() {
        StatusCode::TOO_MANY_REQUESTS => {
            let wait = response.headers().get("retry-after")
                .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
            if let Some(seconds) = wait {
                format!("{} {seconds} {}", text("Лимит Spotify. Повторите через", "Spotify rate limit. Retry in"), text("с.", "s."))
            } else {
                text("Достигнут лимит Spotify. Повторите позже.", "Spotify rate limit reached. Retry later.").into()
            }
        }
        StatusCode::FORBIDDEN => text(
            "Spotify закрыл доступ. Проверьте права пользователя, настройки приложения и Premium владельца.",
            "Spotify denied access. Check user permissions, app settings and the app owner's Premium subscription."
        ).into(),
        StatusCode::NOT_FOUND => text(
            "Ссылка недоступна для этого аккаунта. Редакционные плейлисты Spotify не поддерживаются.",
            "This link is unavailable to this account. Spotify editorial playlists are unsupported."
        ).into(),
        StatusCode::BAD_REQUEST => text("Spotify отклонил запрос. Проверьте ссылку или текст поиска.", "Spotify rejected the request. Check the link or search text.").into(),
        _ => unavailable(),
    }
}

fn check_id(id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err(text("Проверьте ссылку Spotify.", "Check the Spotify link.").into());
    }
    Ok(())
}

fn name(item: &Value) -> Option<String> {
    Some(item["name"].as_str()?.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn song(item: &Value) -> Option<Song> {
    if item["type"] != "track" || item["is_local"] == true {
        return None;
    }
    let id = item["id"].as_str()?;
    let artists: Vec<_> = item["artists"]
        .as_array()?
        .iter()
        .filter_map(name)
        .collect();
    let ms = item["duration_ms"].as_u64()?;
    if !valid_id(id) || artists.is_empty() || ms == 0 {
        return None;
    }
    Some(Song {
        id: id.into(),
        title: name(item)?,
        artists,
        seconds: ms as f64 / 1000.,
    })
}

pub(super) const MAX_ITEMS: usize = 500;

impl Api {
    pub(in crate::server::spotify) async fn search(
        &self,
        query: &str,
    ) -> Result<Vec<Song>, String> {
        let query = query.trim();
        if query.is_empty() || query.chars().count() > 250 {
            return Err(text(
                "Введите от 1 до 250 символов для поиска в Spotify.",
                "Enter 1 to 250 characters to search Spotify.",
            )
            .into());
        }
        let response = self
            .get(
                self.session(),
                "search",
                &[("q", query), ("type", "track"), ("limit", "10")],
            )
            .await?;
        Ok(response["tracks"]["items"]
            .as_array()
            .ok_or_else(malformed)?
            .iter()
            .filter_map(song)
            .take(10)
            .collect())
    }

    pub(in crate::server::spotify) async fn track(&self, id: &str) -> Result<Song, String> {
        check_id(id)?;
        let item = self
            .get(self.session(), &format!("tracks/{id}"), &[])
            .await?;
        song(&item).ok_or_else(|| {
            text(
                "У этого трека нет доступных метаданных Spotify.",
                "No Spotify metadata available for this track.",
            )
            .into()
        })
    }

    pub(in crate::server::spotify) async fn playlist(&self, id: &str) -> Result<Playlist, String> {
        self.collection(id, false).await
    }

    pub(in crate::server::spotify) async fn album(&self, id: &str) -> Result<Playlist, String> {
        self.collection(id, true).await
    }

    async fn collection(&self, id: &str, album: bool) -> Result<Playlist, String> {
        check_id(id)?;
        let generation = self.session();
        let kind = if album { "albums" } else { "playlists" };
        let path = format!("{kind}/{id}");
        let mut metadata = self.get(generation, &path, &[]).await?;
        let title = name(&metadata).ok_or_else(malformed)?;
        let subpath = if album { "tracks" } else { "items" };
        // Reuse a complete first page when present. Construct every subsequent URL
        // locally so the bearer token never follows a link from an API response.
        let mut page = metadata[subpath].take();
        let mut songs = Vec::new();
        let mut offset = 0;
        loop {
            if !page["items"].is_array() {
                page = self
                    .get(
                        generation,
                        &format!("{path}/{subpath}"),
                        &[("limit", "50"), ("offset", &offset.to_string())],
                    )
                    .await?;
            }
            if page["offset"].as_u64() != Some(offset as u64) {
                return Err(malformed());
            }
            let items = page["items"].as_array().ok_or_else(malformed)?;
            let total = page["total"].as_u64().ok_or_else(malformed)? as usize;
            if items.is_empty() && offset < total {
                return Err(malformed());
            }
            for item in items.iter().take(MAX_ITEMS - offset) {
                if item["is_local"] == true {
                    continue;
                }
                let track = if album {
                    item
                } else {
                    item.get("item").unwrap_or(&item["track"])
                };
                if let Some(song) = song(track) {
                    songs.push(song);
                }
            }
            offset += items.len();
            if offset >= total || offset >= MAX_ITEMS {
                return Ok(Playlist {
                    title,
                    skipped: total.saturating_sub(songs.len()),
                    songs,
                });
            }
            page = Value::Null;
        }
    }
}
