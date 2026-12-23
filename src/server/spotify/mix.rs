//! An explicitly pasted desktop export contains only names, ids and cue times.
//! Neither media locations nor player settings can be supplied by an export.
use super::{
    api::{Playlist, Song},
    valid_id,
};
use crate::i18n::text;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

const MAX_ITEMS: usize = 2000;

#[derive(Deserialize)]
struct Export {
    format: String,
    id: String,
    title: String,
    tracks: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    id: String,
    title: String,
    artists: Vec<String>,
    ms: u32,
    next: Option<Transition>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Transition {
    to: String,
    a: u32,
    b: u32,
    overlap: u32,
    custom: bool,
    sync: bool,
    item_speed_a: f64,
    item_speed_b: f64,
    preset: Option<u32>,
}

pub(super) struct Import {
    pub id: String,
    pub list: Playlist,
    pub rows: HashMap<String, Value>,
}

fn invalid() -> String {
    text(
        "Проверьте экспорт Luma Mix. Нужен плейлист с переходами из 2–2000 треков.",
        "Check the Luma Mix export. Use a playlist with transitions and 2–2000 tracks.",
    )
    .into()
}

fn label(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}

pub(super) fn parse(data: &Value) -> Result<Import, String> {
    let Export {
        format,
        id,
        title,
        tracks,
    } = serde_json::from_value(data.clone()).map_err(|_| invalid())?;
    if format != "luma-mix-v1"
        || !valid_id(&id)
        || !label(&title)
        || !(2..=MAX_ITEMS).contains(&tracks.len())
    {
        return Err(invalid());
    }
    let mut rows = HashMap::new();
    let mut transitions = 0;
    for (i, row) in tracks.iter().enumerate() {
        if !valid_id(&row.id)
            || !label(&row.title)
            || !(1000..=86_400_000).contains(&row.ms)
            || !(1..=12).contains(&row.artists.len())
            || !row.artists.iter().all(|s| label(s))
        {
            return Err(invalid());
        }
        let mut attrs = json!({"slot":i,"id":row.id,"ms":row.ms});
        if let Some(t) = &row.next {
            let b = tracks.get(i + 1).ok_or_else(invalid)?;
            if b.id != t.to
                || t.a >= row.ms
                || t.b >= b.ms
                || !(1..=120_000).contains(&t.overlap)
                || ![t.item_speed_a, t.item_speed_b]
                    .iter()
                    .all(|v| (0.5..=2.).contains(v))
            {
                return Err(invalid());
            }
            attrs["next"] = json!({"to":t.to,"a":t.a,"b":t.b,"overlap":t.overlap,
                "custom":t.custom,"sync":t.sync,"preset":t.preset,
                "speed_a":t.item_speed_a,"speed_b":t.item_speed_b});
            transitions += 1;
        }
        // The library keeps the first occurrence of each recording. Slot numbers
        // prevent the later occurrence's join from moving to the first one.
        rows.entry(row.id.clone()).or_insert(attrs);
    }
    if transitions == 0 {
        return Err(invalid());
    }
    let songs = tracks
        .into_iter()
        .map(|r| Song {
            id: r.id,
            title: r.title,
            artists: r.artists,
            seconds: f64::from(r.ms) / 1000.,
        })
        .collect();
    Ok(Import {
        id,
        list: Playlist {
            title,
            songs,
            skipped: 0,
        },
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, audio::crossfade::Reference, engine::Engine};
    const A: &str = "1234567890123456789012";
    const B: &str = "2234567890123456789012";
    const C: &str = "3234567890123456789012";

    fn export() -> Value {
        json!({"format":"luma-mix-v1","title":"Set","id":C,"tracks":[
            {"id":A,"title":"Track 1","artists":["Sky"],"ms":180000,
             "next":{"to":B,"a":170000,"b":3200,"overlap":6000,"custom":true,"sync":false,
                     "itemSpeedA":1,"itemSpeedB":1,"preset":3}},
            {"id":B,"title":"Track 2","artists":["Echo"],"ms":180000},
            {"id":C,"title":"Track 3","artists":["Rain"],"ms":180000}
        ]})
    }

    #[test]
    fn only_the_original_neighbor_gets_a_reference() {
        let mix = parse(&export()).unwrap();
        let row = |id: &str| json!({"spotify_mix":mix.rows[id]});
        assert!(Reference::pair(&row(A), &row(B)).is_some());
        assert!(Reference::pair(&row(A), &row(C)).is_none());
        assert!(Reference::pair(&row(B), &row(A)).is_none());
        let mut data = export();
        data["tracks"][0]["next"]["to"] = json!(C);
        assert!(parse(&data).is_err());
        data["tracks"][0]["next"]["to"] = json!(B);
        data["tracks"][0]["next"]["a"] = json!(180001);
        assert!(parse(&data).is_err());
        data["tracks"][0]["next"]["a"] = json!(1000);
        data["tracks"][0]["title"] = json!("\n");
        assert!(parse(&data).is_err());
    }

    #[test]
    fn large_mix_keeps_the_pair_across_the_catalog_limit() {
        let mut data = export();
        let tracks: Vec<_> = (0..840)
            .map(|i| {
                let mut row = data["tracks"][0].clone();
                row["id"] = json!(format!("{i:022}"));
                row["next"]["to"] = json!(format!("{:022}", i + 1));
                if i == 839 {
                    row["next"] = Value::Null;
                }
                row
            })
            .collect();
        data["tracks"] = json!(tracks);
        let mix = parse(&data).unwrap();
        assert_eq!(mix.list.songs.len(), 840);
        assert_eq!(
            mix.rows[&format!("{:022}", 499)]["next"]["to"],
            format!("{:022}", 500)
        );
        assert_eq!(mix.rows[&format!("{:022}", 839)]["slot"], 839);
    }

    #[tokio::test]
    #[ignore = "Set LUMA_MIX_FILE to a local desktop export. No network access."]
    async fn inspect_desktop_export() {
        let path = std::env::var_os("LUMA_MIX_FILE").expect("LUMA_MIX_FILE");
        let bytes = std::fs::read(path).unwrap();
        let data = serde_json::from_slice(&bytes).unwrap();
        let mixed = parse(&data).unwrap();
        let mut rows: Vec<_> = mixed.rows.into_values().collect();
        rows.sort_by_key(|r| r["slot"].as_u64());
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let mut e = app.inner.lock();
        let pid = e.lib.active.clone();
        let unique = rows.len();
        let items = rows
            .into_iter()
            .map(|row| {
                json!({
                    "url":format!("https://example.test/{}",row["id"].as_str().unwrap()),
                    "title":"Test","spotify_mix":row
                })
            })
            .collect();
        assert_eq!(e.lib.add(&pid, items), unique);
        let pairs = e.enable_reference_mix(&pid);
        assert_eq!(e.lib.get(&pid).unwrap().smart_mix(), pairs > 0);
        println!(
            "tracks={} unique={unique} adjacent={pairs}",
            mixed.list.songs.len()
        );
    }

    #[tokio::test]
    async fn matched_mix_roundtrips_with_its_original_order_and_cues() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = App::new(dir.path());
        let mix = parse(&export()).unwrap();
        let pid = {
            let mut e = app.inner.lock();
            let pid = e.lib.active.clone();
            let tracks = [A, B, C].map(|id| {
                json!({
                    "url":format!("https://example.test/{id}"),"duration":180,"title":"Track",
                    "spotify_mix":mix.rows[id]
                })
            });
            assert_eq!(e.lib.add(&pid, tracks.into()), 3);
            assert_eq!(e.enable_reference_mix(&pid), 1);
            assert!(e.lib.get(&pid).unwrap().smart_mix());
            e.harmonic_off(&pid);
            assert!(!e.lib.get(&pid).unwrap().smart_mix());
            pid
        };
        let res = Engine::harmonic_enable(&app.inner, &pid).await;
        assert_eq!(res["state"], "done");
        app.inner.lock().lib.flush_on_exit();
        let (again, _) = App::new(dir.path());
        let e = again.inner.lock();
        let p = e.lib.get(&pid).unwrap();
        assert!(p.smart_mix());
        assert_eq!(p.tracks[0]["spotify_mix"]["id"], A);
        assert!(Reference::pair(&p.tracks[0], &p.tracks[1]).is_some());
    }
}
