use crate::services::soundcloud;
use anyhow::{anyhow, Result};
use once_cell::sync::Lazy;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use url::Url;

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

static NEXT_DATA_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<script[^>]*id=["']__NEXT_DATA__["'][^>]*>(.*?)</script>"#).unwrap()
});
static YM_USER_PL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^/users/([^/]+)/playlists/(\d+)").unwrap());
static YM_UUID_PL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^/playlists/([a-z0-9._-]+)").unwrap());
static YM_ALBUM_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^/album/(\d+)").unwrap());
static SP_PATH_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)/(playlist|album|track)/([a-zA-Z0-9]{10,32})").unwrap());
static SP_URI_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^spotify:(playlist|album|track):([a-zA-Z0-9]{10,32})$").unwrap());
static NUMBER_PREFIX_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*\d{1,4}[.)]\s+").unwrap());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportedTrackLine {
    pub artist: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalImportResult {
    pub source: String,
    pub title: String,
    pub tracks: Vec<ImportedTrackLine>,
    pub txt: String,
}

pub fn format_tracks_as_txt(tracks: &[ImportedTrackLine]) -> String {
    tracks
        .iter()
        .filter(|t| !t.title.trim().is_empty())
        .map(|t| {
            let artist = t.artist.trim();
            let title = t.title.trim();
            if artist.is_empty() {
                title.to_string()
            } else {
                format!("{artist} - {title}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn parse_plain_track_list(raw: &str) -> Vec<ImportedTrackLine> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for line in raw.lines() {
        let mut s = line.trim().trim_start_matches('\u{feff}').trim();
        if s.is_empty() || s.starts_with('#') {
            // Skip comments and #EXTM3U / #EXTINF lines unless EXTINF carries Artist - Title
            if let Some(rest) = s.strip_prefix("#EXTINF:") {
                if let Some((_, label)) = rest.split_once(',') {
                    s = label.trim();
                } else {
                    continue;
                }
            } else {
                continue;
            }
        }
        // Skip URLs or local file paths inside M3U
        if s.starts_with("http://") || s.starts_with("https://") || s.contains(":\\") {
            continue;
        }
        let cleaned = NUMBER_PREFIX_RE.replace(s, "").trim().to_string();
        if cleaned.is_empty() {
            continue;
        }

        // Support CSV export ("Track Name","Artist Name" or Artist,Title)
        let (artist, title) = if let Some((a, t)) = split_artist_title(&cleaned) {
            (a, t)
        } else {
            (String::new(), cleaned)
        };

        let key = format!(
            "{}::{}",
            artist.to_lowercase(),
            title.to_lowercase()
        );
        if !title.is_empty() && seen.insert(key) {
            out.push(ImportedTrackLine { artist, title });
            if out.len() >= 1000 {
                break;
            }
        }
    }
    out
}

fn split_artist_title(line: &str) -> Option<(String, String)> {
    for sep in [" — ", " – ", " - ", " —", "— ", "\t"] {
        if let Some((left, right)) = line.split_once(sep) {
            let a = left.trim().trim_matches('"').trim();
            let t = right.trim().trim_matches('"').trim();
            if !a.is_empty() && !t.is_empty() {
                return Some((a.to_string(), t.to_string()));
            }
        }
    }
    None
}

fn extract_yandex_tracks_from_array(arr: &[Value]) -> Vec<ImportedTrackLine> {
    let mut out = Vec::new();
    for item in arr {
        let track = item.get("track").unwrap_or(item);
        let title = track
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if title.is_empty() {
            continue;
        }
        let version = track
            .get("version")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let full_title = match version {
            Some(v) if !title.to_lowercase().contains(&v.to_lowercase()) => {
                format!("{title} ({v})")
            }
            _ => title.to_string(),
        };
        let artists: Vec<String> = track
            .get("artists")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.get("name").and_then(|n| n.as_str()))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        out.push(ImportedTrackLine {
            artist: artists.join(", "),
            title: full_title,
        });
        if out.len() >= 1000 {
            break;
        }
    }
    out
}

async fn parse_yandex_url(client: &Client, parsed: &Url) -> Result<ExternalImportResult> {
    let path = parsed.path();
    let mut title = String::new();
    let mut tracks: Vec<ImportedTrackLine> = Vec::new();

    if let Some(caps) = YM_USER_PL_RE.captures(path) {
        let owner = &caps[1];
        let kind = &caps[2];

        // 1) Yandex Music public API (works reliably without SmartCaptcha on public playlists)
        let api_url = format!(
            "https://api.music.yandex.net/users/{}/playlists/{}",
            urlencoding::encode(owner),
            urlencoding::encode(kind)
        );
        if let Ok(resp) = client
            .get(&api_url)
            .header("User-Agent", "Yandex-Music-API")
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(12))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(v) = resp.json::<Value>().await {
                    if let Some(res) = v.get("result") {
                        title = res
                            .get("title")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if let Some(arr) = res.get("tracks").and_then(|x| x.as_array()) {
                            tracks = extract_yandex_tracks_from_array(arr);
                        }
                    }
                }
            }
        }

        // 2) Fallback: Yandex Music web handler
        if tracks.is_empty() {
            let web_url = format!(
                "https://music.yandex.ru/handlers/playlist.jsx?owner={}&kinds={}&light=false",
                urlencoding::encode(owner),
                urlencoding::encode(kind)
            );
            if let Ok(resp) = client
                .get(&web_url)
                .header("User-Agent", BROWSER_UA)
                .header("Referer", parsed.as_str())
                .header("X-Requested-With", "XMLHttpRequest")
                .header("Accept", "application/json")
                .timeout(Duration::from_secs(12))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(v) = resp.json::<Value>().await {
                        if let Some(pl) = v.get("playlist") {
                            if title.is_empty() {
                                title = pl
                                    .get("title")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .trim()
                                    .to_string();
                            }
                            if let Some(arr) = pl.get("tracks").and_then(|x| x.as_array()) {
                                tracks = extract_yandex_tracks_from_array(arr);
                            }
                        }
                    }
                }
            }
        }
    } else if let Some(caps) = YM_UUID_PL_RE.captures(path) {
        let uuid = &caps[1];
        let api_url = format!(
            "https://api.music.yandex.net/playlist/{}",
            urlencoding::encode(uuid)
        );
        if let Ok(resp) = client
            .get(&api_url)
            .header("User-Agent", "Yandex-Music-API")
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(12))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(v) = resp.json::<Value>().await {
                    let root = v.get("result").unwrap_or(&v);
                    title = root
                        .get("title")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if let Some(arr) = root.get("tracks").and_then(|x| x.as_array()) {
                        tracks = extract_yandex_tracks_from_array(arr);
                    }
                }
            }
        }
    } else if let Some(caps) = YM_ALBUM_RE.captures(path) {
        let album_id = &caps[1];
        let api_url = format!(
            "https://api.music.yandex.net/albums/{}/with-tracks",
            urlencoding::encode(album_id)
        );
        if let Ok(resp) = client
            .get(&api_url)
            .header("User-Agent", "Yandex-Music-API")
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(12))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(v) = resp.json::<Value>().await {
                    if let Some(res) = v.get("result") {
                        title = res
                            .get("title")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if let Some(vols) = res.get("volumes").and_then(|x| x.as_array()) {
                            for vol in vols {
                                if let Some(arr) = vol.as_array() {
                                    tracks.extend(extract_yandex_tracks_from_array(arr));
                                }
                            }
                        }
                    }
                }
            }
        }
    } else {
        return Err(anyhow!(
            "Неподдерживаемая ссылка Яндекс Музыки. Поддерживаются публичные плейлисты и альбомы."
        ));
    }

    if tracks.is_empty() {
        return Err(anyhow!(
            "Не удалось получить треки из Яндекс Музыки. Убедитесь, что плейлист открыт (публичный), или вставьте список треков вручную."
        ));
    }

    if title.is_empty() {
        title = "Импорт из Яндекс Музыки".to_string();
    }
    let txt = format_tracks_as_txt(&tracks);
    Ok(ExternalImportResult {
        source: "yandex".to_string(),
        title,
        tracks,
        txt,
    })
}

async fn parse_spotify_url(client: &Client, kind: &str, id: &str) -> Result<ExternalImportResult> {
    let embed_url = format!("https://open.spotify.com/embed/{kind}/{id}");
    let resp = client
        .get(&embed_url)
        .header("User-Agent", BROWSER_UA)
        .header("Accept", "text/html,application/xhtml+xml")
        .header("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8")
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .map_err(|e| anyhow!("Не удалось подключиться к Spotify: {e}"))?;

    if !resp.status().is_success() {
        return Err(anyhow!(
            "Spotify вернул HTTP {}. Проверьте, что плейлист публичный.",
            resp.status().as_u16()
        ));
    }

    let html = resp
        .text()
        .await
        .map_err(|_| anyhow!("Не удалось прочитать страницу Spotify"))?;

    let mut title = String::new();
    let mut tracks: Vec<ImportedTrackLine> = Vec::new();

    if let Some(caps) = NEXT_DATA_RE.captures(&html) {
        if let Ok(v) = serde_json::from_str::<Value>(&caps[1]) {
            if let Some(entity) = v.pointer("/props/pageProps/state/data/entity") {
                title = entity
                    .get("name")
                    .or_else(|| entity.get("title"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();

                if let Some(list) = entity.get("trackList").and_then(|x| x.as_array()) {
                    for item in list {
                        let t = item
                            .get("title")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .trim();
                        let a = item
                            .get("subtitle")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .replace('\u{a0}', " ")
                            .trim()
                            .to_string();
                        if !t.is_empty() {
                            tracks.push(ImportedTrackLine {
                                artist: a,
                                title: t.to_string(),
                            });
                        }
                    }
                } else if kind == "track" {
                    let t = entity
                        .get("name")
                        .or_else(|| entity.get("title"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim();
                    let artists: Vec<String> = entity
                        .get("artists")
                        .and_then(|x| x.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();
                    if !t.is_empty() {
                        tracks.push(ImportedTrackLine {
                            artist: artists.join(", "),
                            title: t.to_string(),
                        });
                    }
                }
            }
        }
    }

    if tracks.is_empty() {
        return Err(anyhow!(
            "Не удалось извлечь треки из Spotify. Убедитесь, что плейлист публичный, или вставьте список треков в формате TXT."
        ));
    }

    if title.is_empty() {
        title = "Импорт из Spotify".to_string();
    }
    let txt = format_tracks_as_txt(&tracks);
    Ok(ExternalImportResult {
        source: "spotify".to_string(),
        title,
        tracks,
        txt,
    })
}

fn sc_item_to_imported(item: &Value) -> Option<ImportedTrackLine> {
    let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
    if title.is_empty() {
        return None;
    }
    let artist = item
        .pointer("/publisher_metadata/artist")
        .and_then(|v| v.as_str())
        .or_else(|| item.pointer("/user/username").and_then(|v| v.as_str()))
        .unwrap_or("")
        .trim()
        .to_string();
    Some(ImportedTrackLine {
        artist,
        title: title.to_string(),
    })
}

async fn parse_soundcloud_url(client: &Client, parsed: &Url) -> Result<ExternalImportResult> {
    let resolved = soundcloud::resolve_public_url(client, parsed.as_str())
        .await
        .map_err(|_| {
            anyhow!("Не удалось загрузить ссылку SoundCloud. Убедитесь, что трек, плейлист или профиль открыты.")
        })?;
    let kind = resolved.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    let mut title = resolved
        .get("title")
        .or_else(|| resolved.get("username"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let mut tracks: Vec<ImportedTrackLine> = Vec::new();

    match kind {
        "track" => {
            if let Some(line) = sc_item_to_imported(&resolved) {
                tracks.push(line);
            }
        }
        "playlist" => {
            if let Some(arr) = resolved.get("tracks").and_then(|v| v.as_array()) {
                let mut stub_ids = Vec::new();
                for item in arr.iter().take(200) {
                    if let Some(line) = sc_item_to_imported(item) {
                        tracks.push(line);
                    } else if let Some(id) = item.get("id").and_then(|v| v.as_i64()) {
                        stub_ids.push(id);
                    }
                }
                for chunk in stub_ids.chunks(50) {
                    if let Ok(full_items) = soundcloud::fetch_tracks_by_ids(client, chunk).await {
                        for item in full_items {
                            if let Some(line) = sc_item_to_imported(&item) {
                                tracks.push(line);
                            }
                        }
                    }
                }
            }
        }
        "user" => {
            if let Some(uid) = resolved.get("id").and_then(|v| v.as_i64()) {
                if let Ok(list) = soundcloud::fetch_user_tracks(client, uid, 50).await {
                    if let Some(arr) = list.get("collection").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(line) = sc_item_to_imported(item) {
                                tracks.push(line);
                            }
                        }
                    }
                }
            }
        }
        _ => {
            return Err(anyhow!(
                "Неподдерживаемая ссылка SoundCloud. Поддерживаются треки, плейлисты и профили артистов."
            ));
        }
    }

    if tracks.is_empty() {
        return Err(anyhow!(
            "По этой ссылке SoundCloud не найдено доступных публичных треков."
        ));
    }
    if title.is_empty() {
        title = "Импорт из SoundCloud".to_string();
    }
    let txt = format_tracks_as_txt(&tracks);
    Ok(ExternalImportResult {
        source: "soundcloud".to_string(),
        title,
        tracks,
        txt,
    })
}

pub async fn parse_external_import(
    client: &Client,
    url_raw: Option<&str>,
    text_raw: Option<&str>,
) -> Result<Value> {
    let url_str = url_raw.map(str::trim).unwrap_or("");
    let text_str = text_raw.map(str::trim).unwrap_or("");

    let result = if !url_str.is_empty() {
        if let Some(caps) = SP_URI_RE.captures(url_str) {
            parse_spotify_url(client, &caps[1].to_ascii_lowercase(), &caps[2]).await?
        } else {
            let parsed = Url::parse(url_str)
                .map_err(|_| anyhow!("Укажите корректную ссылку Яндекс Музыки или Spotify"))?;
            let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
            if host.ends_with("music.yandex.ru")
                || host.ends_with("music.yandex.com")
                || host.ends_with("music.yandex.by")
                || host.ends_with("music.yandex.kz")
                || host.ends_with("music.yandex.ua")
            {
                parse_yandex_url(client, &parsed).await?
            } else if host.ends_with("spotify.com") {
                let caps = SP_PATH_RE.captures(parsed.path()).ok_or_else(|| {
                    anyhow!(
                        "Неподдерживаемая ссылка Spotify. Поддерживаются плейлисты, альбомы и треки."
                    )
                })?;
                parse_spotify_url(client, &caps[1].to_ascii_lowercase(), &caps[2]).await?
            } else if host == "soundcloud.com"
                || host.ends_with(".soundcloud.com")
            {
                parse_soundcloud_url(client, &parsed).await?
            } else {
                return Err(anyhow!(
                    "Поддерживаются публичные ссылки Яндекс Музыки, Spotify и SoundCloud, а также списки TXT/CSV/M3U."
                ));
            }
        }
    } else if !text_str.is_empty() {
        let tracks = parse_plain_track_list(text_str);
        if tracks.is_empty() {
            return Err(anyhow!(
                "В тексте не найдено ни одной строки с треками (формат: Исполнитель - Название)."
            ));
        }
        let txt = format_tracks_as_txt(&tracks);
        ExternalImportResult {
            source: "text".to_string(),
            title: "Импортированный плейлист".to_string(),
            tracks,
            txt,
        }
    } else {
        return Err(anyhow!("Вставьте ссылку Яндекс Музыки / Spotify или список треков."));
    };

    Ok(json!(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_plain_track_list_and_txt_format() {
        let input = "\
# comment
1. 5opka, MellSher - Imbalance
2) Face — СПАСАТЕЛЬНЫЙ КРУГ
madk1d – супермаркет
#EXTINF:180,Дайте танк (!) - М
https://example.com/skip
";
        let tracks = parse_plain_track_list(input);
        assert_eq!(tracks.len(), 4);
        assert_eq!(tracks[0].artist, "5opka, MellSher");
        assert_eq!(tracks[0].title, "Imbalance");
        assert_eq!(tracks[1].artist, "Face");
        assert_eq!(tracks[1].title, "СПАСАТЕЛЬНЫЙ КРУГ");
        assert_eq!(tracks[3].artist, "Дайте танк (!)");
        assert_eq!(tracks[3].title, "М");

        let txt = format_tracks_as_txt(&tracks);
        assert!(txt.contains("5opka, MellSher - Imbalance"));
        assert!(txt.contains("Face - СПАСАТЕЛЬНЫЙ КРУГ"));
    }
}
