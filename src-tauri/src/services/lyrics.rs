use crate::db::MusicDb;
use crate::models::{LyricsEntry, Track};
use crate::utils::now_ms;
use anyhow::{anyhow, Result};
use reqwest::Client;
use serde::Deserialize;
use std::time::Duration;

const LRCLIB_BASE: &str = "https://lrclib.net/api";
const USER_AGENT: &str = "YouMP3/1.9 (local desktop music player)";
const NOT_FOUND_TTL_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibItem {
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    duration: Option<f64>,
}

fn pick_best_match(results: Vec<LrcLibItem>, duration_sec: f64) -> Option<LrcLibItem> {
    let mut best: Option<(i32, LrcLibItem)> = None;
    for item in results {
        let has_synced = item.synced_lyrics.as_deref().map(|s| !s.is_empty()).unwrap_or(false);
        let has_plain = item.plain_lyrics.as_deref().map(|s| !s.is_empty()).unwrap_or(false);
        if !has_synced && !has_plain && !item.instrumental {
            continue;
        }
        let mut score = if has_synced {
            50
        } else if has_plain {
            20
        } else {
            10
        };
        if let Some(item_dur) = item.duration {
            if duration_sec > 0.0 && item_dur > 0.0 {
                let diff = (item_dur - duration_sec).abs();
                if diff <= 4.0 {
                    score += 40;
                } else if diff <= 10.0 {
                    score += 15;
                } else if diff > 25.0 {
                    score -= 30;
                }
            }
        }
        if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
            best = Some((score, item));
        }
    }
    best.map(|(_, item)| item)
}

async fn fetch_lrclib_get(client: &Client, url: &str) -> Result<Option<LrcLibItem>> {
    let res = client
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(8))
        .send()
        .await?;
    if res.status().as_u16() == 404 {
        return Ok(None);
    }
    if !res.status().is_success() {
        return Err(anyhow!("LRCLib HTTP {}", res.status().as_u16()));
    }
    Ok(res.json::<LrcLibItem>().await.ok())
}

async fn fetch_lrclib_search(client: &Client, url: &str) -> Result<Vec<LrcLibItem>> {
    let res = client
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(8))
        .send()
        .await?;
    if res.status().as_u16() == 404 {
        return Ok(vec![]);
    }
    if !res.status().is_success() {
        return Err(anyhow!("LRCLib HTTP {}", res.status().as_u16()));
    }
    Ok(res.json::<Vec<LrcLibItem>>().await.unwrap_or_default())
}

pub async fn get_lyrics(
    client: &Client,
    db: &MusicDb,
    track: &Track,
    force: bool,
) -> Result<LyricsEntry> {
    if track.id.is_empty() {
        return Err(anyhow!("Track id is required"));
    }
    let existing = db.get_lyrics(&track.id);
    if !force {
        if let Some(ex) = &existing {
            if ex.status != "not_found" {
                return Ok(ex.clone());
            }
            if now_ms() - ex.updated_at.unwrap_or(0) < NOT_FOUND_TTL_MS {
                return Ok(ex.clone());
            }
        }
    }

    let track_name = track.title.trim();
    let artist_name = track.artist.trim();
    let album_name = track.album.trim();
    let duration_sec = track.duration_sec.round() as i64;

    let mut matched: Option<LrcLibItem> = None;
    if !track_name.is_empty() {
        let mut params = vec![("track_name", track_name.to_string())];
        if !artist_name.is_empty() {
            params.push(("artist_name", artist_name.to_string()));
        }
        if !album_name.is_empty() {
            params.push(("album_name", album_name.to_string()));
        }
        if duration_sec > 0 {
            params.push(("duration", duration_sec.to_string()));
        }
        let query: String = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(params)
            .finish();
        if let Ok(Some(direct)) = fetch_lrclib_get(client, &format!("{LRCLIB_BASE}/get?{query}")).await {
            let has_any = direct.synced_lyrics.as_deref().map(|s| !s.is_empty()).unwrap_or(false)
                || direct.plain_lyrics.as_deref().map(|s| !s.is_empty()).unwrap_or(false)
                || direct.instrumental;
            if has_any {
                matched = Some(direct);
            }
        }

        if matched.is_none() {
            let mut sparams = vec![("track_name", track_name.to_string())];
            if !artist_name.is_empty() {
                sparams.push(("artist_name", artist_name.to_string()));
            }
            let squery: String = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(sparams)
                .finish();
            if let Ok(list) =
                fetch_lrclib_search(client, &format!("{LRCLIB_BASE}/search?{squery}")).await
            {
                matched = pick_best_match(list, duration_sec as f64);
            }
        }
    }

    let synced_lrc = matched
        .as_ref()
        .and_then(|m| m.synced_lyrics.clone())
        .filter(|s| !s.is_empty());
    let plain_lyrics = matched
        .as_ref()
        .and_then(|m| m.plain_lyrics.clone())
        .filter(|s| !s.is_empty());
    let instrumental = matched.as_ref().map(|m| m.instrumental).unwrap_or(false);
    let status = if instrumental {
        "instrumental"
    } else if synced_lrc.is_some() {
        "synced"
    } else if plain_lyrics.is_some() {
        "plain"
    } else {
        "not_found"
    }
    .to_string();

    let saved_offset = db.get_lyrics_offset(&track.id).map(|(ms, _)| ms);
    let saved = db.save_lyrics(&LyricsEntry {
        track_id: track.id.clone(),
        synced_lrc,
        plain_lyrics,
        instrumental,
        status,
        offset_ms: saved_offset
            .or_else(|| existing.as_ref().map(|e| e.offset_ms))
            .unwrap_or(0),
        source: "lrclib".to_string(),
        updated_at: Some(now_ms()),
    });

    Ok(LyricsEntry {
        updated_at: None,
        ..saved
    })
}

pub fn update_lyrics_offset(db: &MusicDb, track_id: &str, offset_ms: f64) -> Result<LyricsEntry> {
    if !offset_ms.is_finite() {
        return Err(anyhow!("Invalid offset_ms"));
    }
    let rounded = (offset_ms.round() as i64).clamp(-60000, 60000);
    if let Some(updated) = db.update_lyrics_offset(track_id, rounded) {
        return Ok(updated);
    }
    Ok(db.save_lyrics(&LyricsEntry {
        track_id: track_id.to_string(),
        synced_lrc: None,
        plain_lyrics: None,
        instrumental: false,
        status: "not_found".to_string(),
        offset_ms: rounded,
        source: "lrclib".to_string(),
        updated_at: Some(now_ms()),
    }))
}
