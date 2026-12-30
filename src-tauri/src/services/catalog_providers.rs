use crate::models::{Contributor, EntityIdentity, Track};
use crate::services::catalog::{
    encode_sc_id, CatalogAlbum, CatalogArtist, CatalogService, SC_ID_OFFSET,
};
use crate::services::identity::{classify_version, normalize_isrc, VersionKind};
use crate::services::soundcloud;
use crate::utils::artist_search::artist_key;
use crate::utils::now_ms;
use anyhow::{anyhow, Result};
use once_cell::sync::Lazy;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::time::Duration;

pub const YTM_ID_OFFSET: i64 = 40_000_000_000_000;
pub const YTM_ID_MAX: i64 = 49_999_999_999_999;

const YTMUSIC_SEARCH_URL: &str = "https://music.youtube.com/youtubei/v1/search?prettyPrint=false";
const YTMUSIC_BROWSE_URL: &str = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";
const WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const YTM_SONGS_PARAMS: &str = "EgWKAQIIAWoMEAMQBBAJEAoQBRAV";
const YTM_VIDEOS_PARAMS: &str = "EgWKAQIQAWoMEAMQBBAJEAoQBRAV";
const YTM_ALBUMS_PARAMS: &str = "EgWKAQIYAWoMEAMQBBAJEAoQBRAV";
const YTM_ARTISTS_PARAMS: &str = "EgWKAQIgAWoMEAMQBBAJEAoQBRAV";

static YT_VID_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[\w-]{11}$").unwrap());
static DUR_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(?:(\d+):)?(\d{1,2}):(\d{2})$").unwrap());
static YEAR_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b(19\d{2}|20\d{2})\b").unwrap());
static LH3_SIZE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"=w(\d+)-h(\d+)[^&\s]*|=s(\d+)[^&\s]*").unwrap());
static LISTENER_NUM_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)(\d[\d\s.,]*)\s*(млрд|млн|тыс\.?|b|m|k)?").unwrap());
static YTM_PREFIX_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?iu)^(?:исполнитель|музыкант|артист|artist|musician)\s*[•·-]\s*").unwrap());
static REUPLOAD_HINT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(reupload|re-upload|leak|leaked|слив|перезалив|mirror|fan\s*upload|archive\s*upload)\b")
        .unwrap()
});
static URL_EXTRACT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"https?://[^\s"'<>)\]]+"#).unwrap());

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogProviders {
    #[serde(default = "default_true")]
    pub yandex: bool,
    #[serde(default = "default_true")]
    pub ytmusic: bool,
    #[serde(default = "default_true")]
    pub itunes: bool,
    #[serde(default = "default_true")]
    pub soundcloud: bool,
}

impl Default for CatalogProviders {
    fn default() -> Self {
        Self {
            yandex: true,
            ytmusic: true,
            itunes: true,
            soundcloud: true,
        }
    }
}

impl CatalogProviders {
    pub fn from_query_or_pref(query_param: Option<&str>, pref: Option<&str>) -> Self {
        let raw = query_param
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| pref.map(str::trim).filter(|s| !s.is_empty()));
        let Some(raw) = raw else {
            return Self::default();
        };
        if raw.starts_with('{') {
            if let Ok(mut parsed) = serde_json::from_str::<CatalogProviders>(raw) {
                if !parsed.any_enabled() {
                    parsed = Self::default();
                }
                return parsed;
            }
        }
        let mut p = Self {
            yandex: false,
            ytmusic: false,
            itunes: false,
            soundcloud: false,
        };
        for token in raw.split(',').map(|s| s.trim().to_ascii_lowercase()) {
            match token.as_str() {
                "yandex" | "ym" => p.yandex = true,
                "ytmusic" | "youtube" | "yt" => p.ytmusic = true,
                "itunes" | "apple" | "it" => p.itunes = true,
                "soundcloud" | "sc" => p.soundcloud = true,
                "all" => return Self::default(),
                _ => {}
            }
        }
        if !p.any_enabled() {
            Self::default()
        } else {
            p
        }
    }

    pub fn any_enabled(&self) -> bool {
        self.yandex || self.ytmusic || self.itunes || self.soundcloud
    }

    pub fn active_names(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.yandex {
            out.push("yandex");
        }
        if self.ytmusic {
            out.push("ytmusic");
        }
        if self.itunes {
            out.push("itunes");
        }
        if self.soundcloud {
            out.push("soundcloud");
        }
        out
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProviderSearchResult {
    pub tracks: Vec<Track>,
    pub unverified_tracks: Vec<Track>,
    pub artists: Vec<CatalogArtist>,
    pub albums: Vec<CatalogAlbum>,
    pub has_more_tracks: bool,
    pub status: &'static str,
}

#[inline]
pub fn is_ytm_id(id: i64) -> bool {
    (YTM_ID_OFFSET + 1..=YTM_ID_MAX).contains(&id)
}

/// Deterministic safe JS-integer ID for YouTube Music string browseIds (`UC...`, `MPREb_...`).
/// Same native ID produces the exact same `i64` across machines and restarts.
pub fn encode_ytm_id(entity_type: &str, native_id: &str) -> i64 {
    let trimmed = native_id.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let mut hasher = Sha256::new();
    hasher.update(format!("ytm:{entity_type}:{trimmed}").as_bytes());
    let bytes = hasher.finalize();
    let val = u64::from_be_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]);
    YTM_ID_OFFSET + 1 + (val % 9_000_000_000_000) as i64
}

pub fn upgrade_yt_thumb(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if (trimmed.contains("googleusercontent.com") || trimmed.contains("ggpht.com"))
        && LH3_SIZE_RE.is_match(trimmed)
    {
        if let Some(caps) = LH3_SIZE_RE.captures(trimmed) {
            let w: Option<u32> = caps.get(1).and_then(|m| m.as_str().parse().ok());
            let h: Option<u32> = caps.get(2).and_then(|m| m.as_str().parse().ok());
            if let (Some(w), Some(h)) = (w, h) {
                if w > 0 && h > 0 && w.abs_diff(h) > 8 {
                    // Rectangular image (artist banner / wide preview): preserve aspect ratio without blind crop.
                    return LH3_SIZE_RE.replace(trimmed, "=s800").to_string();
                }
            }
        }
        LH3_SIZE_RE.replace(trimmed, "=w600-h600-l90-rj").to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn extract_urls_from_text(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for m in URL_EXTRACT_RE.find_iter(text) {
        let u = m.as_str().trim_end_matches(['.', ',', ';', '!']);
        if !u.is_empty() && !out.iter().any(|x| x == u) {
            out.push(u.to_string());
        }
    }
    out
}

fn ytmusic_context_ru() -> Value {
    json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": "1.20250101.01.00",
            "hl": "ru",
            "gl": "RU"
        }
    })
}

fn runs_text(val: &Value) -> String {
    if let Some(s) = val.as_str() {
        return s.trim().to_string();
    }
    val.get("runs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
                .collect::<String>()
                .trim()
                .to_string()
        })
        .unwrap_or_default()
}

fn parse_duration_sec(s: &str) -> f64 {
    let Some(caps) = DUR_RE.captures(s.trim()) else {
        return 0.0;
    };
    let h: f64 = caps
        .get(1)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0.0);
    let m: f64 = caps
        .get(2)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0.0);
    let sec: f64 = caps
        .get(3)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0.0);
    h * 3600.0 + m * 60.0 + sec
}

fn collect_nodes<'a>(root: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match root {
        Value::Array(arr) => {
            for item in arr {
                collect_nodes(item, key, out);
            }
        }
        Value::Object(map) => {
            if let Some(v) = map.get(key) {
                if v.is_object() {
                    out.push(v);
                }
            }
            for v in map.values() {
                if v.is_object() || v.is_array() {
                    collect_nodes(v, key, out);
                }
            }
        }
        _ => {}
    }
}

fn extract_best_thumbnail(node: &Value) -> String {
    let arr = node
        .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
        .or_else(|| node.pointer("/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails"))
        .or_else(|| node.pointer("/thumbnail/thumbnails"))
        .and_then(|v| v.as_array());
    let Some(arr) = arr else {
        return String::new();
    };
    let square_best = arr
        .iter()
        .filter(|t| {
            let w = t.get("width").and_then(|v| v.as_u64()).unwrap_or(0);
            let h = t.get("height").and_then(|v| v.as_u64()).unwrap_or(0);
            let u = t.get("url").and_then(|v| v.as_str()).unwrap_or("");
            w > 0 && h > 0 && w.abs_diff(h) <= 4 && !u.is_empty()
        })
        .max_by_key(|t| t.get("width").and_then(|v| v.as_u64()).unwrap_or(0));
    let chosen = square_best.or_else(|| arr.last());
    chosen
        .and_then(|t| t.get("url"))
        .and_then(|v| v.as_str())
        .map(upgrade_yt_thumb)
        .unwrap_or_default()
}

fn extract_next_continuation(root: &Value) -> Option<String> {
    let mut nodes = Vec::new();
    collect_nodes(root, "nextContinuationData", &mut nodes);
    for n in nodes {
        if let Some(tok) = n.get("continuation").and_then(|v| v.as_str()) {
            if !tok.trim().is_empty() {
                return Some(tok.to_string());
            }
        }
    }
    None
}

/// Parse YouTube Music monthly listener string (RU/EN).
/// Strictly rejects subscriber, play, and view counts so non-listener counts
/// are NEVER displayed as monthly listeners.
pub fn parse_ytm_monthly_listeners(raw: &str) -> Option<(Option<u64>, String)> {
    let normalized = raw.trim().replace('\u{a0}', " ");
    let trimmed = YTM_PREFIX_RE.replace(&normalized, "").trim().to_string();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    if lower.contains("подпис")
        || lower.contains("subscriber")
        || lower.contains("просмотр")
        || lower.contains("views")
        || lower.contains("прослушив")
        || lower.contains("plays")
    {
        return None;
    }
    let is_monthly = lower.contains("слушател")
        || lower.contains("monthly listener")
        || lower.contains("monthly audience");
    if !is_monthly {
        return None;
    }
    let parsed_num = LISTENER_NUM_RE.captures(&trimmed).and_then(|caps| {
        let num_raw = caps.get(1)?.as_str().replace(' ', "").replace(',', ".");
        let mult_str = caps
            .get(2)
            .map(|m| m.as_str().to_ascii_lowercase())
            .unwrap_or_default();
        let val: f64 = num_raw.parse().ok()?;
        let mult = match mult_str.as_str() {
            "млрд" | "b" => 1_000_000_000.0,
            "млн" | "m" => 1_000_000.0,
            "тыс" | "тыс." | "k" => 1_000.0,
            _ => 1.0,
        };
        let n = (val * mult).round();
        if n > 0.0 && n.is_finite() {
            Some(n as u64)
        } else {
            None
        }
    });
    Some((parsed_num, trimmed))
}

async fn post_ytmusic(
    client: &Client,
    url: &str,
    body: Value,
    timeout_ms: u64,
) -> Result<Value> {
    let res = client
        .post(url)
        .header("User-Agent", WEB_UA)
        .header("Origin", "https://music.youtube.com")
        .header("Referer", "https://music.youtube.com/")
        .header("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.5")
        .json(&body)
        .timeout(Duration::from_millis(timeout_ms))
        .send()
        .await?;
    if !res.status().is_success() {
        return Err(anyhow!("YouTube Music HTTP {}", res.status().as_u16()));
    }
    Ok(res.json::<Value>().await?)
}

fn parse_ytm_song_item(
    renderer: &Value,
    catalog: &CatalogService,
    from_videos_tab: bool,
    album_cover_fallback: Option<&str>,
) -> Option<Track> {
    let watch_ep = renderer
        .pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint")
        .or_else(|| {
            renderer.pointer(
                "/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/navigationEndpoint/watchEndpoint",
            )
        });
    let video_id = renderer
        .pointer("/playlistItemData/videoId")
        .or_else(|| watch_ep.and_then(|w| w.get("videoId")))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !YT_VID_RE.is_match(video_id) {
        return None;
    }

    let video_type = watch_ep
        .and_then(|w| {
            w.pointer(
                "/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType",
            )
        })
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let title = renderer
        .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
        .map(runs_text)
        .unwrap_or_default();
    if title.is_empty() {
        return None;
    }

    let mut contributors: Vec<Contributor> = Vec::new();
    let mut album_title = String::new();
    let mut album_id: i64 = 0;
    let mut duration_sec = 0.0;
    let mut uploader = String::new();

    if let Some(runs) = renderer
        .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs")
        .and_then(|v| v.as_array())
    {
        let mut fallback_artist_parts: Vec<String> = Vec::new();
        let mut seen_bullet = false;
        for run in runs {
            let text = run.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == "•" {
                seen_bullet = true;
                continue;
            }
            if DUR_RE.is_match(trimmed) {
                duration_sec = parse_duration_sec(trimmed);
                continue;
            }
            let lower = trimmed.to_lowercase();
            if matches!(
                lower.as_str(),
                "song" | "video" | "песня" | "видео" | "трек" | "эпизод" | "подкаст"
            ) || lower.contains("просмотр")
                || lower.contains("views")
                || lower.contains("прослушив")
                || lower.contains("plays")
            {
                continue;
            }
            let page_type = run
                .pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let browse_id = run
                .pointer("/navigationEndpoint/browseEndpoint/browseId")
                .and_then(|v| v.as_str())
                .unwrap_or("");

            if page_type == "MUSIC_PAGE_TYPE_ARTIST" || browse_id.starts_with("UC") {
                let enc_id = if !browse_id.is_empty() {
                    let id = encode_ytm_id("artist", browse_id);
                    catalog.register_ytm_entity("artist", browse_id, id, trimmed, "");
                    id
                } else {
                    0
                };
                if !contributors.iter().any(|c| c.name == trimmed) {
                    contributors.push(Contributor {
                        id: enc_id,
                        name: trimmed.to_string(),
                    });
                }
            } else if page_type == "MUSIC_PAGE_TYPE_ALBUM" || browse_id.starts_with("MPREb_") {
                if album_title.is_empty() {
                    album_title = trimmed.to_string();
                    if !browse_id.is_empty() {
                        album_id = encode_ytm_id("album", browse_id);
                        catalog.register_ytm_entity("album", browse_id, album_id, trimmed, "");
                    }
                }
            } else if !seen_bullet && trimmed != "," && trimmed != "&" && trimmed != "и" {
                fallback_artist_parts.push(trimmed.to_string());
            } else if seen_bullet && uploader.is_empty() && contributors.is_empty() {
                fallback_artist_parts.push(trimmed.to_string());
            }
        }
        if contributors.is_empty() {
            if let Some(first) = fallback_artist_parts.first() {
                uploader = first.clone();
                contributors.push(Contributor {
                    id: 0,
                    name: first.clone(),
                });
            }
        } else {
            uploader = contributors
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
        }
    }

    // Duration may also sit in fixedColumns (on album / artist track lists)
    if duration_sec <= 0.0 {
        if let Some(fc) = renderer.get("fixedColumns").and_then(|v| v.as_array()) {
            for col in fc {
                if let Some(txt) = col
                    .pointer("/musicResponsiveListItemFixedColumnRenderer/text")
                    .map(runs_text)
                {
                    if DUR_RE.is_match(&txt) {
                        duration_sec = parse_duration_sec(&txt);
                        break;
                    }
                }
            }
        }
    }

    let is_explicit = renderer
        .get("badges")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter().any(|b| {
                b.pointer("/musicInlineBadgeRenderer/icon/iconType")
                    .and_then(|v| v.as_str())
                    == Some("MUSIC_EXPLICIT_BADGE")
            })
        })
        .unwrap_or(false);

    let primary_artist = contributors
        .first()
        .map(|c| c.name.clone())
        .unwrap_or_default();
    let primary_artist_id = contributors.first().map(|c| c.id).unwrap_or(0);
    let raw_cover_url = extract_best_thumbnail(renderer);
    let alb_cover = album_cover_fallback.map(str::trim).unwrap_or("");
    let cover_fallback = if !raw_cover_url.is_empty()
        && !crate::services::identity::is_letterboxed_video_thumb(&raw_cover_url)
    {
        raw_cover_url
    } else if !alb_cover.is_empty() {
        alb_cover.to_string()
    } else if !raw_cover_url.is_empty() {
        raw_cover_url
    } else {
        format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg")
    };

    let ver = classify_version(&title);
    let is_ugc = video_type == "MUSIC_VIDEO_TYPE_UGC"
        || (from_videos_tab && video_type != "MUSIC_VIDEO_TYPE_OMV" && video_type != "MUSIC_VIDEO_TYPE_ATV")
        || REUPLOAD_HINT_RE.is_match(&title);

    let release_tier = if is_ugc {
        "unverified"
    } else if album_title.is_empty() || ver == VersionKind::Demo || video_type == "MUSIC_VIDEO_TYPE_OMV" {
        "rare"
    } else {
        "official"
    };

    let source_url = if is_ugc {
        format!("https://www.youtube.com/watch?v={video_id}")
    } else {
        format!("https://music.youtube.com/watch?v={video_id}")
    };

    Some(Track {
        id: format!("yt:{video_id}"),
        source: "youtube".to_string(),
        deezer_id: 0,
        title,
        artist: primary_artist,
        artist_id: primary_artist_id,
        contributors,
        album: album_title,
        album_id,
        duration_sec,
        cover_url: cover_fallback,
        isrc: String::new(),
        is_explicit,
        source_url,
        source_label: Some(if is_ugc {
            "YouTube (загрузка)".to_string()
        } else {
            "YouTube Music".to_string()
        }),
        release_tier: Some(release_tier.to_string()),
        uploader: (!uploader.is_empty()).then_some(uploader),
        version_tag: ver.as_tag().map(|s| s.to_string()),
        playable: Some(true),
        ..Default::default()
    })
}

fn parse_ytm_artist_item(renderer: &Value, catalog: &CatalogService) -> Option<CatalogArtist> {
    let browse_id = renderer
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .and_then(|v| v.as_str())
        .filter(|s| s.starts_with("UC"))?;
    let name = renderer
        .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
        .map(runs_text)
        .unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    let picture_url = extract_best_thumbnail(renderer);
    let sub_text = renderer
        .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text")
        .map(runs_text)
        .unwrap_or_default();
    let monthly = parse_ytm_monthly_listeners(&sub_text);
    let encoded_id = encode_ytm_id("artist", browse_id);
    let link = format!("https://music.youtube.com/channel/{browse_id}");
    catalog.register_ytm_entity("artist", browse_id, encoded_id, &name, &link);

    Some(CatalogArtist {
        id: encoded_id,
        name,
        picture_url,
        nb_fan: 0,
        nb_album: 0,
        link,
        source: Some("ytmusic".into()),
        source_label: Some("YouTube Music".into()),
        monthly_listeners: monthly.as_ref().and_then(|(n, _)| *n),
        monthly_listeners_label: monthly.as_ref().map(|(_, s)| s.clone()),
        monthly_listeners_source: monthly.map(|_| "YouTube Music".into()),
        verified: None,
        native_id: Some(browse_id.to_string()),
        followers_count: None,
    })
}

fn parse_ytm_album_item(renderer: &Value, catalog: &CatalogService) -> Option<CatalogAlbum> {
    let browse_id = renderer
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .and_then(|v| v.as_str())
        .filter(|s| s.starts_with("MPREb_") || s.starts_with("OLAK5uy_"))?;
    let title = renderer
        .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text")
        .map(runs_text)
        .unwrap_or_default();
    if title.is_empty() {
        return None;
    }
    let mut artist = String::new();
    let mut artist_id = 0i64;
    let mut release_date = String::new();
    let mut record_type = "album".to_string();

    if let Some(runs) = renderer
        .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs")
        .and_then(|v| v.as_array())
    {
        for run in runs {
            let text = run.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
            if text.is_empty() || text == "•" {
                continue;
            }
            let lower = text.to_lowercase();
            if matches!(lower.as_str(), "сингл" | "single") {
                record_type = "single".into();
                continue;
            }
            if matches!(lower.as_str(), "ep" | "мини-альбом") {
                record_type = "single".into();
                continue;
            }
            if matches!(lower.as_str(), "альбом" | "album") {
                record_type = "album".into();
                continue;
            }
            if YEAR_RE.is_match(text) && text.len() == 4 {
                release_date = format!("{text}-01-01");
                continue;
            }
            let a_bid = run
                .pointer("/navigationEndpoint/browseEndpoint/browseId")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if artist.is_empty() && !matches!(lower.as_str(), "сборник" | "compilation") {
                artist = text.to_string();
                if a_bid.starts_with("UC") {
                    artist_id = encode_ytm_id("artist", a_bid);
                    catalog.register_ytm_entity("artist", a_bid, artist_id, text, "");
                }
            }
        }
    }

    let encoded_id = encode_ytm_id("album", browse_id);
    let link = format!("https://music.youtube.com/browse/{browse_id}");
    catalog.register_ytm_entity("album", browse_id, encoded_id, &title, &link);

    Some(CatalogAlbum {
        id: encoded_id,
        title,
        artist,
        artist_id,
        cover_url: extract_best_thumbnail(renderer),
        release_date,
        nb_tracks: 0,
        record_type,
        link,
        source: Some("ytmusic".into()),
        source_label: Some("YouTube Music".into()),
        native_id: Some(browse_id.to_string()),
    })
}

pub async fn search_ytmusic(
    client: &Client,
    catalog: &CatalogService,
    query: &str,
    kind: &str,
    page: usize,
) -> ProviderSearchResult {
    let q = query.trim();
    if q.is_empty() {
        return ProviderSearchResult {
            status: "empty",
            ..Default::default()
        };
    }

    let k = kind.to_lowercase();
    let want_t = matches!(k.as_str(), "all" | "tracks" | "track");
    let want_a = page == 0 && matches!(k.as_str(), "all" | "artists" | "artist");
    let want_al = page == 0 && matches!(k.as_str(), "all" | "albums" | "album");

    let songs_fut = async {
        if !want_t {
            return Ok(None);
        }
        if page > 0 {
            let Some(ctoken) = catalog.get_ytm_continuation(q, page) else {
                return Ok(None);
            };
            let url = format!(
                "{YTMUSIC_SEARCH_URL}&ctoken={}&continuation={}&type=next",
                urlencoding::encode(&ctoken),
                urlencoding::encode(&ctoken)
            );
            let data = post_ytmusic(client, &url, json!({ "context": ytmusic_context_ru() }), 4500)
                .await?;
            return Ok(Some(data));
        }
        let body = json!({
            "context": ytmusic_context_ru(),
            "query": q,
            "params": YTM_SONGS_PARAMS
        });
        let data = post_ytmusic(client, YTMUSIC_SEARCH_URL, body, 4500).await?;
        Ok::<Option<Value>, anyhow::Error>(Some(data))
    };

    let videos_fut = async {
        if !want_t || page > 0 {
            return None;
        }
        let body = json!({
            "context": ytmusic_context_ru(),
            "query": q,
            "params": YTM_VIDEOS_PARAMS
        });
        post_ytmusic(client, YTMUSIC_SEARCH_URL, body, 4200).await.ok()
    };

    let artists_fut = async {
        if !want_a {
            return None;
        }
        let body = json!({
            "context": ytmusic_context_ru(),
            "query": q,
            "params": YTM_ARTISTS_PARAMS
        });
        post_ytmusic(client, YTMUSIC_SEARCH_URL, body, 4200).await.ok()
    };

    let albums_fut = async {
        if !want_al {
            return None;
        }
        let body = json!({
            "context": ytmusic_context_ru(),
            "query": q,
            "params": YTM_ALBUMS_PARAMS
        });
        post_ytmusic(client, YTMUSIC_SEARCH_URL, body, 4200).await.ok()
    };

    let (songs_res, videos_opt, artists_opt, albums_opt) =
        tokio::join!(songs_fut, videos_fut, artists_fut, albums_fut);

    let mut out = ProviderSearchResult::default();
    let mut seen_track_ids = HashSet::new();
    let mut ok_any = false;

    if let Ok(Some(data)) = songs_res {
        ok_any = true;
        if let Some(next_tok) = extract_next_continuation(&data) {
            catalog.store_ytm_continuation(q, page + 1, next_tok);
            out.has_more_tracks = true;
        }
        let mut renderers = Vec::new();
        collect_nodes(&data, "musicResponsiveListItemRenderer", &mut renderers);
        for r in renderers {
            if let Some(t) = parse_ytm_song_item(r, catalog, false, None) {
                if seen_track_ids.insert(t.id.clone()) {
                    if t.release_tier.as_deref() == Some("unverified") {
                        out.unverified_tracks.push(t);
                    } else {
                        out.tracks.push(t);
                    }
                }
            }
        }
    }

    if let Some(vdata) = videos_opt {
        ok_any = true;
        let mut renderers = Vec::new();
        collect_nodes(&vdata, "musicResponsiveListItemRenderer", &mut renderers);
        for r in renderers.into_iter().take(12) {
            if let Some(t) = parse_ytm_song_item(r, catalog, true, None) {
                if seen_track_ids.insert(t.id.clone()) {
                    if t.release_tier.as_deref() == Some("unverified") {
                        out.unverified_tracks.push(t);
                    } else {
                        out.tracks.push(t);
                    }
                }
            }
        }
    }

    if let Some(adata) = artists_opt {
        ok_any = true;
        let mut renderers = Vec::new();
        collect_nodes(&adata, "musicResponsiveListItemRenderer", &mut renderers);
        let mut seen = HashSet::new();
        for r in renderers {
            if let Some(a) = parse_ytm_artist_item(r, catalog) {
                if seen.insert(a.id) {
                    out.artists.push(a);
                }
            }
        }
    }

    if let Some(aldata) = albums_opt {
        ok_any = true;
        let mut renderers = Vec::new();
        collect_nodes(&aldata, "musicResponsiveListItemRenderer", &mut renderers);
        let mut seen = HashSet::new();
        for r in renderers {
            if let Some(al) = parse_ytm_album_item(r, catalog) {
                if seen.insert(al.id) {
                    out.albums.push(al);
                }
            }
        }
    }

    out.status = if !ok_any {
        "error"
    } else if out.tracks.is_empty()
        && out.unverified_tracks.is_empty()
        && out.artists.is_empty()
        && out.albums.is_empty()
    {
        "empty"
    } else {
        "ok"
    };
    out
}

pub async fn fetch_ytmusic_artist(
    client: &Client,
    catalog: &CatalogService,
    browse_id: &str,
    encoded_id: i64,
) -> Result<Value> {
    let data = post_ytmusic(
        client,
        YTMUSIC_BROWSE_URL,
        json!({
            "context": ytmusic_context_ru(),
            "browseId": browse_id
        }),
        6000,
    )
    .await?;

    let header = data
        .pointer("/header/musicImmersiveHeaderRenderer")
        .or_else(|| data.pointer("/header/musicVisualHeaderRenderer"))
        .ok_or_else(|| anyhow!("YouTube Music artist header missing"))?;

    let name = header
        .get("title")
        .map(runs_text)
        .unwrap_or_default();
    if name.is_empty() {
        return Err(anyhow!("YouTube Music artist name empty"));
    }
    let picture_url = extract_best_thumbnail(header);
    let monthly_raw = header
        .get("monthlyListenerCount")
        .map(runs_text)
        .unwrap_or_default();
    let monthly = parse_ytm_monthly_listeners(&monthly_raw);
    let link = format!("https://music.youtube.com/channel/{browse_id}");
    catalog.register_ytm_entity("artist", browse_id, encoded_id, &name, &link);

    let artist = CatalogArtist {
        id: encoded_id,
        name: name.clone(),
        picture_url,
        nb_fan: 0,
        nb_album: 0,
        link,
        source: Some("ytmusic".into()),
        source_label: Some("YouTube Music".into()),
        monthly_listeners: monthly.as_ref().and_then(|(n, _)| *n),
        monthly_listeners_label: monthly.as_ref().map(|(_, s)| s.clone()),
        monthly_listeners_source: monthly.map(|_| "YouTube Music".into()),
        verified: Some(true),
        native_id: Some(browse_id.to_string()),
        followers_count: None,
    };

    let mut top_tracks: Vec<Track> = Vec::new();
    let mut seen_t = HashSet::new();
    let mut list_items = Vec::new();
    collect_nodes(&data, "musicResponsiveListItemRenderer", &mut list_items);
    for r in list_items {
        if let Some(mut t) = parse_ytm_song_item(r, catalog, false, None) {
            if t.artist.is_empty() {
                t.artist = name.clone();
                t.artist_id = encoded_id;
            }
            if t.release_tier.as_deref() != Some("unverified") && seen_t.insert(t.id.clone()) {
                top_tracks.push(t);
            }
        }
    }

    let mut songs_browse_id: Option<String> = None;
    let mut shelves = Vec::new();
    collect_nodes(&data, "musicShelfRenderer", &mut shelves);
    for sh in shelves {
        if let Some(bid) = sh
            .pointer("/bottomEndpoint/browseEndpoint/browseId")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            songs_browse_id = Some(bid.to_string());
            break;
        }
    }
    if let Some(ref sbid) = songs_browse_id {
        catalog.register_ytm_artist_songs_browse_id(encoded_id, sbid);
    }

    let mut albums: Vec<CatalogAlbum> = Vec::new();
    let mut seen_al = HashSet::new();
    let mut related: Vec<CatalogArtist> = Vec::new();
    let mut seen_rel = HashSet::new();
    let mut two_row = Vec::new();
    collect_nodes(&data, "musicTwoRowItemRenderer", &mut two_row);
    for item in two_row {
        let title = item.get("title").map(runs_text).unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let bid = item
            .pointer("/navigationEndpoint/browseEndpoint/browseId")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let page_type = item
            .pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let thumb = extract_best_thumbnail(item);
        let sub = item.get("subtitle").map(runs_text).unwrap_or_default();

        if page_type == "MUSIC_PAGE_TYPE_ALBUM" || bid.starts_with("MPREb_") {
            let aid = encode_ytm_id("album", bid);
            if aid > 0 && seen_al.insert(aid) {
                let link = format!("https://music.youtube.com/browse/{bid}");
                catalog.register_ytm_entity("album", bid, aid, &title, &link);
                let year = YEAR_RE
                    .captures(&sub)
                    .and_then(|c| c.get(1))
                    .map(|m| format!("{}-01-01", m.as_str()))
                    .unwrap_or_default();
                let sub_l = sub.to_lowercase();
                let record_type = if sub_l.contains("сингл")
                    || sub_l.contains("single")
                    || sub_l.contains("ep")
                {
                    "single"
                } else {
                    "album"
                }
                .to_string();
                albums.push(CatalogAlbum {
                    id: aid,
                    title,
                    artist: name.clone(),
                    artist_id: encoded_id,
                    cover_url: thumb,
                    release_date: year,
                    nb_tracks: 0,
                    record_type,
                    link,
                    source: Some("ytmusic".into()),
                    source_label: Some("YouTube Music".into()),
                    native_id: Some(bid.to_string()),
                });
            }
        } else if (page_type == "MUSIC_PAGE_TYPE_ARTIST" || bid.starts_with("UC"))
            && bid != browse_id
        {
            let rid = encode_ytm_id("artist", bid);
            if rid > 0 && rid != encoded_id && seen_rel.insert(rid) {
                let link = format!("https://music.youtube.com/channel/{bid}");
                catalog.register_ytm_entity("artist", bid, rid, &title, &link);
                related.push(CatalogArtist {
                    id: rid,
                    name: title,
                    picture_url: thumb,
                    nb_fan: 0,
                    nb_album: 0,
                    link,
                    source: Some("ytmusic".into()),
                    source_label: Some("YouTube Music".into()),
                    monthly_listeners: None,
                    monthly_listeners_label: None,
                    monthly_listeners_source: None,
                    verified: None,
                    native_id: Some(bid.to_string()),
                    followers_count: None,
                });
            }
        }
    }

    albums.sort_by(|a, b| b.release_date.cmp(&a.release_date));
    related.truncate(12);

    Ok(json!({
        "artist": artist,
        "popularTracks": top_tracks,
        "topTracks": top_tracks,
        "allTracks": top_tracks,
        "tracksMeta": {
            "total": Value::Null,
            "page": 0,
            "perPage": top_tracks.len(),
            "hasMore": songs_browse_id.is_some(),
            "nextPage": Value::Null,
            "cursor": songs_browse_id,
            "strategy": if songs_browse_id.is_some() { "ytm_playlist" } else { "albums_fallback" }
        },
        "albums": albums,
        "related": related
    }))
}

pub async fn fetch_ytmusic_artist_tracks_page(
    client: &Client,
    catalog: &CatalogService,
    browse_or_continuation: &str,
    is_continuation: bool,
    fallback_artist_name: &str,
    fallback_artist_id: i64,
) -> Result<(Vec<Track>, Option<String>)> {
    let data = if is_continuation {
        let url = format!(
            "{YTMUSIC_BROWSE_URL}&ctoken={}&continuation={}&type=next",
            urlencoding::encode(browse_or_continuation),
            urlencoding::encode(browse_or_continuation)
        );
        post_ytmusic(client, &url, json!({ "context": ytmusic_context_ru() }), 6000).await?
    } else {
        post_ytmusic(
            client,
            YTMUSIC_BROWSE_URL,
            json!({
                "context": ytmusic_context_ru(),
                "browseId": browse_or_continuation
            }),
            6000,
        )
        .await?
    };

    let next_cursor = extract_next_continuation(&data);
    let mut tracks = Vec::new();
    let mut seen = HashSet::new();
    let mut renderers = Vec::new();
    collect_nodes(&data, "musicResponsiveListItemRenderer", &mut renderers);
    for r in renderers {
        if let Some(mut t) = parse_ytm_song_item(r, catalog, false, None) {
            if t.artist.is_empty() && !fallback_artist_name.is_empty() {
                t.artist = fallback_artist_name.to_string();
                t.artist_id = fallback_artist_id;
            }
            if t.release_tier.as_deref() != Some("unverified") && seen.insert(t.id.clone()) {
                tracks.push(t);
            }
        }
    }
    Ok((tracks, next_cursor))
}

pub async fn fetch_ytmusic_album(
    client: &Client,
    catalog: &CatalogService,
    browse_id: &str,
    encoded_id: i64,
) -> Result<Value> {
    let data = post_ytmusic(
        client,
        YTMUSIC_BROWSE_URL,
        json!({
            "context": ytmusic_context_ru(),
            "browseId": browse_id
        }),
        6000,
    )
    .await?;

    let mut headers = Vec::new();
    collect_nodes(&data, "musicResponsiveHeaderRenderer", &mut headers);
    collect_nodes(&data, "musicDetailHeaderRenderer", &mut headers);
    let header = headers
        .first()
        .copied()
        .ok_or_else(|| anyhow!("YouTube Music album header missing"))?;

    let title = header.get("title").map(runs_text).unwrap_or_default();
    let cover_url = extract_best_thumbnail(header);
    let strap_runs = header
        .pointer("/straplineTextOne/runs")
        .or_else(|| header.pointer("/subtitle/runs"))
        .and_then(|v| v.as_array());
    let mut artist_name = String::new();
    let mut artist_id = 0i64;
    if let Some(runs) = strap_runs {
        for r in runs {
            let txt = r.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
            if txt.is_empty() || txt == "•" {
                continue;
            }
            let bid = r
                .pointer("/navigationEndpoint/browseEndpoint/browseId")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if bid.starts_with("UC") {
                artist_name = txt.to_string();
                artist_id = encode_ytm_id("artist", bid);
                catalog.register_ytm_entity("artist", bid, artist_id, txt, "");
                break;
            } else if artist_name.is_empty()
                && !matches!(txt.to_lowercase().as_str(), "альбом" | "album" | "сингл" | "single" | "ep")
            {
                artist_name = txt.to_string();
            }
        }
    }
    let subtitle_text = header.get("subtitle").map(runs_text).unwrap_or_default();
    let release_date = YEAR_RE
        .captures(&subtitle_text)
        .and_then(|c| c.get(1))
        .map(|m| format!("{}-01-01", m.as_str()))
        .unwrap_or_default();
    let sub_l = subtitle_text.to_lowercase();
    let record_type = if sub_l.contains("сингл") || sub_l.contains("single") || sub_l.contains("ep")
    {
        "single"
    } else {
        "album"
    }
    .to_string();

    let mut tracks: Vec<Track> = Vec::new();
    let mut renderers = Vec::new();
    collect_nodes(&data, "musicResponsiveListItemRenderer", &mut renderers);
    for (idx, r) in renderers.into_iter().enumerate() {
        let alb_cov = (!cover_url.is_empty()).then_some(cover_url.as_str());
        if let Some(mut t) = parse_ytm_song_item(r, catalog, false, alb_cov) {
            if t.artist.is_empty() {
                t.artist = artist_name.clone();
                t.artist_id = artist_id;
            }
            t.album = title.clone();
            t.album_id = encoded_id;
            if !cover_url.is_empty()
                && (t.cover_url.is_empty()
                    || crate::services::identity::is_letterboxed_video_thumb(&t.cover_url))
            {
                t.cover_url = cover_url.clone();
            }
            t.disc_number = Some(1);
            t.track_position = Some((idx + 1) as i64);
            t.release_tier = Some("official".into());
            tracks.push(t);
        }
    }

    let link = format!("https://music.youtube.com/browse/{browse_id}");
    catalog.register_ytm_entity("album", browse_id, encoded_id, &title, &link);
    let album = CatalogAlbum {
        id: encoded_id,
        title,
        artist: artist_name,
        artist_id,
        cover_url,
        release_date,
        nb_tracks: tracks.len() as i64,
        record_type,
        link,
        source: Some("ytmusic".into()),
        source_label: Some("YouTube Music".into()),
        native_id: Some(browse_id.to_string()),
    };

    Ok(json!({ "album": album, "tracks": tracks }))
}

pub async fn fetch_ytmusic_track(client: &Client, video_id: &str) -> Result<Track> {
    if !YT_VID_RE.is_match(video_id) {
        return Err(anyhow!("Invalid YouTube video id"));
    }
    let oembed_url = format!(
        "https://www.youtube.com/oembed?url=https://www.youtube.com/watch?v={video_id}&format=json"
    );
    let res = client
        .get(&oembed_url)
        .header("User-Agent", WEB_UA)
        .timeout(Duration::from_secs(5))
        .send()
        .await?;
    if !res.status().is_success() {
        return Err(anyhow!("YouTube track not found"));
    }
    let val: Value = res.json().await?;
    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let author = val
        .get("author_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .trim_end_matches(" - Topic")
        .to_string();
    let thumb = val
        .get("thumbnail_url")
        .and_then(|v| v.as_str())
        .map(upgrade_yt_thumb)
        .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"));
    let ver = classify_version(&title);
    Ok(Track {
        id: format!("yt:{video_id}"),
        source: "youtube".into(),
        title,
        artist: author.clone(),
        contributors: if !author.is_empty() {
            vec![Contributor {
                id: 0,
                name: author.clone(),
            }]
        } else {
            vec![]
        },
        cover_url: thumb,
        source_url: format!("https://music.youtube.com/watch?v={video_id}"),
        source_label: Some("YouTube Music".into()),
        uploader: (!author.is_empty()).then_some(author),
        version_tag: ver.as_tag().map(|s| s.to_string()),
        playable: Some(true),
        ..Default::default()
    })
}

// --- SoundCloud Public Web Catalog Adapter ---

pub fn normalize_sc_track(raw: &Value) -> Option<Track> {
    let raw_id = raw.get("id").and_then(|v| v.as_i64()).filter(|&n| n > 0)?;
    let title = raw
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }
    let user_id = raw
        .pointer("/user/id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let username = raw
        .pointer("/user/username")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let verified = raw
        .pointer("/user/verified")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let pub_artist = raw
        .pointer("/publisher_metadata/artist")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let artist = if !pub_artist.is_empty() {
        pub_artist.to_string()
    } else {
        username.clone()
    };
    let encoded_artist_id = if user_id > 0 {
        encode_sc_id(user_id)
    } else {
        0
    };
    let isrc = raw
        .pointer("/publisher_metadata/isrc")
        .and_then(|v| v.as_str())
        .and_then(normalize_isrc)
        .unwrap_or_default();
    let album = raw
        .pointer("/publisher_metadata/album_title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let is_explicit = raw
        .pointer("/publisher_metadata/explicit")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let duration_sec = (raw.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0) / 1000.0).round();
    let artwork = raw
        .get("artwork_url")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| raw.pointer("/user/avatar_url").and_then(|v| v.as_str()))
        .map(soundcloud::upgrade_artwork_url)
        .unwrap_or_default();
    let source_url = raw
        .get("permalink_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let playable = soundcloud::is_item_playable(raw);
    let ver = classify_version(&title);

    // Determine tier honestly:
    // - Verified artist account or valid ISRC -> official (or rare if demo)
    // - Artist's own unverified account (uploader matches artist & no reupload hint) -> rare
    // - Third-party fan/reupload account -> unverified
    let uploader_matches_artist = !username.is_empty()
        && (pub_artist.is_empty() || artist_key(&username) == artist_key(pub_artist));
    let has_reupload_hint =
        REUPLOAD_HINT_RE.is_match(&title) || REUPLOAD_HINT_RE.is_match(&username);
    let release_tier = if has_reupload_hint {
        "unverified"
    } else if verified || !isrc.is_empty() {
        if ver == VersionKind::Demo {
            "rare"
        } else {
            "official"
        }
    } else if uploader_matches_artist && !title.contains(" - ") {
        // Solo uploader posting under their own SoundCloud profile (early releases, demos, singles)
        "rare"
    } else {
        "unverified"
    };

    Some(Track {
        id: format!("sc:{raw_id}"),
        source: "soundcloud".into(),
        deezer_id: 0,
        title,
        artist: artist.clone(),
        artist_id: encoded_artist_id,
        contributors: if !artist.is_empty() {
            vec![Contributor {
                id: encoded_artist_id,
                name: artist,
            }]
        } else {
            vec![]
        },
        album,
        album_id: 0,
        duration_sec,
        cover_url: artwork,
        isrc,
        is_explicit,
        source_url,
        source_label: Some("SoundCloud".into()),
        release_tier: Some(release_tier.into()),
        uploader: (!username.is_empty()).then_some(username),
        version_tag: ver.as_tag().map(|s| s.to_string()),
        playable: Some(playable),
        ..Default::default()
    })
}

pub fn normalize_sc_artist(raw: &Value) -> Option<CatalogArtist> {
    let raw_id = raw.get("id").and_then(|v| v.as_i64()).filter(|&n| n > 0)?;
    let name = raw
        .get("username")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            raw.get("full_name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })?
        .to_string();
    let picture_url = raw
        .get("avatar_url")
        .and_then(|v| v.as_str())
        .map(soundcloud::upgrade_artwork_url)
        .unwrap_or_default();
    let link = raw
        .get("permalink_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let verified = raw
        .get("verified")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let track_count = raw.get("track_count").and_then(|v| v.as_i64()).unwrap_or(0);
    let followers_count = raw.get("followers_count").and_then(|v| v.as_u64());
    Some(CatalogArtist {
        id: encode_sc_id(raw_id),
        name,
        picture_url,
        // SoundCloud exposes followers, NOT monthly listeners — never substitute!
        nb_fan: 0,
        nb_album: track_count,
        link,
        source: Some("soundcloud".into()),
        source_label: Some("SoundCloud".into()),
        monthly_listeners: None,
        monthly_listeners_label: None,
        monthly_listeners_source: None,
        verified: Some(verified),
        native_id: Some(raw_id.to_string()),
        followers_count,
    })
}

pub fn sc_user_description_urls(raw: &Value) -> Vec<String> {
    let desc = raw
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mut urls = extract_urls_from_text(desc);
    if let Some(uri) = raw.get("permalink_url").and_then(|v| v.as_str()) {
        if !uri.trim().is_empty() {
            urls.push(uri.trim().to_string());
        }
    }
    urls
}

pub fn promote_sc_own_profile_track(t: &mut Track) {
    if t.release_tier.as_deref() == Some("unverified") && !REUPLOAD_HINT_RE.is_match(&t.title) {
        t.release_tier = Some("rare".into());
    }
}

pub async fn search_soundcloud(
    client: &Client,
    query: &str,
    kind: &str,
    offset: usize,
) -> ProviderSearchResult {
    let q = query.trim();
    if q.is_empty() {
        return ProviderSearchResult {
            status: "empty",
            ..Default::default()
        };
    }
    let k = kind.to_lowercase();
    let want_t = matches!(k.as_str(), "all" | "tracks" | "track");
    let want_a = offset == 0 && matches!(k.as_str(), "all" | "artists" | "artist");

    let tracks_fut = async {
        if !want_t {
            return Ok(None);
        }
        tokio::time::timeout(
            Duration::from_millis(4500),
            soundcloud::search_tracks_catalog(client, q, 18, offset),
        )
        .await
        .map_err(|_| anyhow!("timeout"))?
        .map(Some)
    };
    let users_fut = async {
        if !want_a {
            return None;
        }
        tokio::time::timeout(
            Duration::from_millis(4200),
            soundcloud::search_users_catalog(client, q, 8),
        )
        .await
        .ok()
        .and_then(|r| r.ok())
    };

    let (tracks_res, users_opt) = tokio::join!(tracks_fut, users_fut);

    let mut out = ProviderSearchResult::default();
    let mut ok_any = false;
    let mut timed_out = false;

    match tracks_res {
        Ok(Some(val)) => {
            ok_any = true;
            if let Some(arr) = val.get("collection").and_then(|v| v.as_array()) {
                out.has_more_tracks =
                    arr.len() >= 15 || val.get("next_href").and_then(|v| v.as_str()).is_some();
                for item in arr {
                    if let Some(t) = normalize_sc_track(item) {
                        if t.release_tier.as_deref() == Some("unverified") {
                            out.unverified_tracks.push(t);
                        } else {
                            out.tracks.push(t);
                        }
                    }
                }
            }
        }
        Err(e) if e.to_string().contains("timeout") => timed_out = true,
        _ => {}
    }

    if let Some(uval) = users_opt {
        ok_any = true;
        if let Some(arr) = uval.get("collection").and_then(|v| v.as_array()) {
            for item in arr {
                let track_count = item.get("track_count").and_then(|v| v.as_i64()).unwrap_or(0);
                let verified = item.get("verified").and_then(|v| v.as_bool()).unwrap_or(false);
                if track_count <= 0 && !verified {
                    continue;
                }
                if let Some(a) = normalize_sc_artist(item) {
                    if !verified && crate::services::identity::is_reupload_account_hint(&a.name, &a.link) {
                        continue;
                    }
                    out.artists.push(a);
                }
            }
        }
    }

    out.status = if !ok_any {
        if timed_out {
            "timeout"
        } else {
            "error"
        }
    } else if out.tracks.is_empty() && out.unverified_tracks.is_empty() && out.artists.is_empty() {
        "empty"
    } else {
        "ok"
    };
    out
}

pub async fn fetch_soundcloud_artist(
    client: &Client,
    sc_user_id: i64,
    encoded_id: i64,
) -> Result<Value> {
    let (user_res, tracks_res) = tokio::join!(
        soundcloud::fetch_user(client, sc_user_id),
        soundcloud::fetch_user_tracks(client, sc_user_id, 50)
    );
    let user_raw = user_res?;
    let mut artist = normalize_sc_artist(&user_raw)
        .ok_or_else(|| anyhow!("SoundCloud artist not found"))?;
    artist.id = encoded_id;
    let mut tracks = Vec::new();
    let mut next_href: Option<String> = None;
    if let Ok(tv) = tracks_res {
        next_href = tv
            .get("next_href")
            .and_then(|v| v.as_str())
            .filter(|s| s.starts_with("https://api-v2.soundcloud.com/"))
            .map(str::to_string);
        if let Some(arr) = tv.get("collection").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(mut t) = normalize_sc_track(item) {
                    // Tracks directly on the artist's own SoundCloud profile are artist uploads
                    if t.release_tier.as_deref() == Some("unverified") && !REUPLOAD_HINT_RE.is_match(&t.title) {
                        t.release_tier = Some("rare".into());
                    }
                    tracks.push(t);
                }
            }
        }
    }
    let popular: Vec<Track> = tracks.iter().take(15).cloned().collect();
    let total = user_raw.get("track_count").and_then(|v| v.as_u64());
    Ok(json!({
        "artist": artist,
        "popularTracks": popular,
        "topTracks": popular,
        "allTracks": tracks,
        "tracksMeta": {
            "total": total,
            "page": 0,
            "perPage": tracks.len(),
            "hasMore": next_href.is_some(),
            "nextPage": Value::Null,
            "cursor": next_href,
            "strategy": "sc_cursor"
        },
        "albums": [],
        "related": []
    }))
}

pub async fn fetch_soundcloud_artist_tracks_page(
    client: &Client,
    next_href: &str,
) -> Result<(Vec<Track>, Option<String>)> {
    let tv = soundcloud::fetch_user_tracks_next(client, next_href).await?;
    let next = tv
        .get("next_href")
        .and_then(|v| v.as_str())
        .filter(|s| s.starts_with("https://api-v2.soundcloud.com/"))
        .map(str::to_string);
    let mut tracks = Vec::new();
    if let Some(arr) = tv.get("collection").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(mut t) = normalize_sc_track(item) {
                if t.release_tier.as_deref() == Some("unverified") && !REUPLOAD_HINT_RE.is_match(&t.title) {
                    t.release_tier = Some("rare".into());
                }
                tracks.push(t);
            }
        }
    }
    Ok((tracks, next))
}

pub fn sc_identity_entry(raw_id: i64, name: &str, link: &str) -> EntityIdentity {
    EntityIdentity {
        entity_type: "artist".into(),
        service: "soundcloud".into(),
        native_id: raw_id.to_string(),
        encoded_id: SC_ID_OFFSET + raw_id,
        track_id: String::new(),
        canonical_id: String::new(),
        display_name: name.to_string(),
        source_url: link.to_string(),
        extra_json: "{}".into(),
        algo_version: crate::services::identity::IDENTITY_ALGO_VERSION.into(),
        updated_at: now_ms(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monthly_listener_parser_accepts_listeners_and_rejects_subscribers() {
        let (n, label) = parse_ytm_monthly_listeners("88,3 млн слушателей в месяц").unwrap();
        assert_eq!(n, Some(88_300_000));
        assert!(label.contains("88,3 млн"));

        let (n2, _) = parse_ytm_monthly_listeners("452 тыс. слушателей в месяц").unwrap();
        assert_eq!(n2, Some(452_000));

        assert!(
            parse_ytm_monthly_listeners("1,2 млн подписчиков").is_none(),
            "subscribers must never be treated as monthly listeners"
        );
        assert!(
            parse_ytm_monthly_listeners("1.5M subscribers").is_none(),
            "EN subscribers must never be treated as monthly listeners"
        );
        assert!(parse_ytm_monthly_listeners("").is_none());
    }

    #[test]
    fn catalog_providers_parses_json_csv_and_fallbacks() {
        let p = CatalogProviders::from_query_or_pref(None, Some(r#"{"yandex":true,"ytmusic":false,"itunes":true,"soundcloud":false}"#));
        assert!(p.yandex && !p.ytmusic && p.itunes && !p.soundcloud);

        let p2 = CatalogProviders::from_query_or_pref(Some("ytmusic,soundcloud"), None);
        assert!(!p2.yandex && p2.ytmusic && !p2.itunes && p2.soundcloud);

        let p3 = CatalogProviders::from_query_or_pref(Some("none"), None);
        assert!(p3.yandex && p3.ytmusic && p3.itunes && p3.soundcloud);
    }

    #[test]
    fn ytm_id_encoding_is_deterministic_and_js_safe() {
        let a = encode_ytm_id("artist", "UC0WP5P-ufpRfjbNrmOWwLBQ");
        let b = encode_ytm_id("artist", "UC0WP5P-ufpRfjbNrmOWwLBQ");
        assert_eq!(a, b);
        assert!(is_ytm_id(a));
        assert!(a < 9_007_199_254_740_991);
    }

    #[test]
    fn soundcloud_track_classifies_verified_rare_and_unverified() {
        let verified_raw = json!({
            "id": 12345,
            "title": "Early Song",
            "duration": 180000,
            "streamable": true,
            "policy": "ALLOW",
            "permalink_url": "https://soundcloud.com/artist/early-song",
            "user": { "id": 77, "username": "Artist", "verified": true, "avatar_url": "https://i1.sndcdn.com/avatars-abc-large.jpg" },
            "publisher_metadata": { "artist": "Artist", "isrc": "USUG12304567" },
            "media": { "transcodings": [{ "url": "https://api-v2.soundcloud.com/media/1", "format": { "protocol": "progressive", "mime_type": "audio/mpeg" } }] }
        });
        let t = normalize_sc_track(&verified_raw).unwrap();
        assert_eq!(t.id, "sc:12345");
        assert_eq!(t.release_tier.as_deref(), Some("official"));
        assert_eq!(t.playable, Some(true));
        assert!(t.cover_url.contains("-t500x500."));

        let unverified_raw = json!({
            "id": 54321,
            "title": "Famous Artist - Unreleased Leak Reupload",
            "duration": 175000,
            "streamable": false,
            "policy": "BLOCK",
            "permalink_url": "https://soundcloud.com/randomfan/reupload",
            "user": { "id": 99, "username": "RandomFan99", "verified": false }
        });
        let u = normalize_sc_track(&unverified_raw).unwrap();
        assert_eq!(u.release_tier.as_deref(), Some("unverified"));
        assert_eq!(u.playable, Some(false));
        assert_eq!(u.uploader.as_deref(), Some("RandomFan99"));
    }

    #[test]
    fn monthly_listener_parser_strips_prefix_and_rejects_views_or_plays() {
        let (n, label) =
            parse_ytm_monthly_listeners("Исполнитель • 1,2 млн слушателей в месяц").unwrap();
        assert_eq!(n, Some(1_200_000));
        assert!(!label.to_lowercase().contains("исполнитель"));
        assert!(parse_ytm_monthly_listeners("5,4 млн просмотров").is_none());
        assert!(parse_ytm_monthly_listeners("2.3M plays").is_none());
    }

    #[test]
    fn upgrade_yt_thumb_preserves_rectangular_aspect_ratio() {
        assert_eq!(
            upgrade_yt_thumb("https://lh3.googleusercontent.com/abc=w226-h226-l90-rj"),
            "https://lh3.googleusercontent.com/abc=w600-h600-l90-rj"
        );
        assert_eq!(
            upgrade_yt_thumb("https://lh3.googleusercontent.com/banner=w544-h306-l90-rj"),
            "https://lh3.googleusercontent.com/banner=s800"
        );
    }

    #[test]
    fn ytm_album_track_inherits_square_album_cover_instead_of_hqdefault() {
        let catalog = CatalogService::new(reqwest::Client::new());
        let renderer = json!({
            "playlistItemData": { "videoId": "dQw4w9WgXcQ" },
            "flexColumns": [
                {
                    "musicResponsiveListItemFlexColumnRenderer": {
                        "text": { "runs": [{ "text": "one more time" }] }
                    }
                },
                {
                    "musicResponsiveListItemFlexColumnRenderer": {
                        "text": { "runs": [{ "text": "тёмный принц" }, { "text": " • " }, { "text": "2:06" }] }
                    }
                }
            ]
        });
        let square_cover = "https://yt3.googleusercontent.com/abc=w600-h600-l90-rj";
        let t = parse_ytm_song_item(&renderer, &catalog, false, Some(square_cover)).unwrap();
        assert_eq!(t.cover_url, square_cover);
        assert!(!t.cover_url.contains("hqdefault.jpg"));
    }
}
