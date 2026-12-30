use crate::models::{SourceMapping, Track};
use crate::utils::{now_ms, now_sec};
use anyhow::{anyhow, Result};
use bytes::Bytes;
use futures_util::StreamExt;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use regex::Regex;
use reqwest::Client;
use serde_json::Value;
use std::time::Duration;
use url::Url;

const SC_HOME_URL: &str = "https://soundcloud.com";
const SC_API_BASE: &str = "https://api-v2.soundcloud.com";
const SC_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const CLIENT_ID_TTL_MS: i64 = 6 * 60 * 60 * 1000;

static SCRIPT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"https://a-v2\.sndcdn\.com/assets/[^"'\s]+\.js"#).unwrap());
static CLIENT_ID_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"client_id\s*:\s*["']([a-zA-Z0-9]{20,40})["']"#).unwrap());
static HLS_UNSUPPORTED_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"#EXT-X-(KEY|BYTERANGE|DISCONTINUITY|STREAM-INF)[:\r\n]").unwrap());
static HLS_MAP_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"^#EXT-X-MAP:URI="([^"]+)"$"#).unwrap());

static CACHED_CLIENT_ID: Lazy<Mutex<Option<(String, i64)>>> = Lazy::new(|| Mutex::new(None));
static CLIENT_ID_FETCH_LOCK: Lazy<tokio::sync::Mutex<()>> =
    Lazy::new(|| tokio::sync::Mutex::new(()));

pub fn is_allowed_media_host(raw_url: &str) -> bool {
    let Ok(u) = Url::parse(raw_url) else {
        return false;
    };
    let host = u.host_str().unwrap_or("");
    u.scheme() == "https"
        && u.username().is_empty()
        && u.password().is_none()
        && u.port().is_none()
        && (host == "sndcdn.com"
            || host.ends_with(".sndcdn.com")
            || host == "soundcloud.cloud"
            || host.ends_with(".soundcloud.cloud")
            || host == "soundcloud.com"
            || host.ends_with(".soundcloud.com"))
}

pub fn invalidate_client_id() {
    *CACHED_CLIENT_ID.lock() = None;
}

pub async fn get_client_id(client: &Client) -> Result<String> {
    if let Some((cid, exp)) = CACHED_CLIENT_ID.lock().as_ref() {
        if now_ms() < *exp {
            return Ok(cid.clone());
        }
    }
    let _guard = CLIENT_ID_FETCH_LOCK.lock().await;
    if let Some((cid, exp)) = CACHED_CLIENT_ID.lock().as_ref() {
        if now_ms() < *exp {
            return Ok(cid.clone());
        }
    }

    let home_res = client
        .get(SC_HOME_URL)
        .header("User-Agent", SC_UA)
        .header("Accept", "text/html")
        .timeout(Duration::from_secs(5))
        .send()
        .await?;
    if !home_res.status().is_success() {
        return Err(anyhow!("SoundCloud home HTTP {}", home_res.status().as_u16()));
    }
    let html = home_res.text().await?;
    let mut scripts: Vec<String> = SCRIPT_RE
        .find_iter(&html)
        .map(|m| m.as_str().to_string())
        .collect();
    scripts.reverse();

    for script_url in scripts.into_iter().take(8) {
        let Ok(js_res) = client
            .get(&script_url)
            .header("User-Agent", SC_UA)
            .timeout(Duration::from_secs(4))
            .send()
            .await
        else {
            continue;
        };
        if !js_res.status().is_success() {
            continue;
        }
        if let Ok(js) = js_res.text().await {
            if let Some(caps) = CLIENT_ID_RE.captures(&js) {
                let cid = caps[1].to_string();
                *CACHED_CLIENT_ID.lock() = Some((cid.clone(), now_ms() + CLIENT_ID_TTL_MS));
                return Ok(cid);
            }
        }
    }
    Err(anyhow!("Could not extract SoundCloud client_id"))
}

async fn fetch_sc_api(
    client: &Client,
    endpoint: &str,
    params: &[(&str, String)],
    retried: bool,
) -> Result<Value> {
    let client_id = get_client_id(client).await?;
    let full = if endpoint.starts_with("https://") {
        endpoint.to_string()
    } else {
        format!("{SC_API_BASE}{endpoint}")
    };
    let mut url = Url::parse(&full)?;
    {
        let mut qp = url.query_pairs_mut();
        for (k, v) in params {
            qp.append_pair(k, v);
        }
        qp.append_pair("client_id", &client_id);
    }

    let res = client
        .get(url)
        .header("User-Agent", SC_UA)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(5))
        .send()
        .await?;

    if matches!(res.status().as_u16(), 401 | 403) && !retried {
        invalidate_client_id();
        return Box::pin(fetch_sc_api(client, endpoint, params, true)).await;
    }
    if !res.status().is_success() {
        return Err(anyhow!("SoundCloud API HTTP {}", res.status().as_u16()));
    }
    Ok(res.json::<Value>().await?)
}

#[derive(Debug, Clone)]
pub struct ScCandidate {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration_sec: f64,
    pub page_url: String,
    pub transcoding_url: String,
    pub is_progressive: bool,
}

fn pick_transcoding(item: &Value) -> Option<(String, bool)> {
    let list = item
        .get("media")
        .and_then(|m| m.get("transcodings"))
        .and_then(|t| t.as_array())?;
    let valid: Vec<&Value> = list
        .iter()
        .filter(|t| {
            let url = t.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let snipped = t.get("snipped").and_then(|v| v.as_bool()).unwrap_or(false);
            let preset = t.get("preset").and_then(|v| v.as_str()).unwrap_or("");
            !url.is_empty() && !snipped && !preset.to_lowercase().contains("preview")
        })
        .collect();
    if valid.is_empty() {
        return None;
    }
    let chosen = valid
        .iter()
        .find(|t| {
            t.pointer("/format/protocol").and_then(|v| v.as_str()) == Some("progressive")
                && t.pointer("/format/mime_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .contains("mpeg")
        })
        .or_else(|| {
            valid.iter().find(|t| {
                t.pointer("/format/protocol").and_then(|v| v.as_str()) == Some("hls")
                    && t.get("preset")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .starts_with("aac_")
            })
        })
        .or_else(|| {
            valid
                .iter()
                .find(|t| t.pointer("/format/protocol").and_then(|v| v.as_str()) == Some("progressive"))
        })?;
    let url = chosen.get("url")?.as_str()?.to_string();
    let is_prog = chosen.pointer("/format/protocol").and_then(|v| v.as_str()) == Some("progressive");
    Some((url, is_prog))
}

fn normalize_sc_item(item: &Value) -> Option<ScCandidate> {
    if !item.get("streamable").and_then(|v| v.as_bool()).unwrap_or(false) {
        return None;
    }
    let policy = item.get("policy").and_then(|v| v.as_str()).unwrap_or("");
    if policy == "BLOCK" || policy == "SNIP" {
        return None;
    }
    let (transcoding_url, is_progressive) = pick_transcoding(item)?;
    let page_url = item.get("permalink_url").and_then(|v| v.as_str())?.to_string();
    if !page_url.starts_with("https://soundcloud.com/") {
        return None;
    }
    let id = item
        .get("id")
        .map(|v| {
            v.as_i64()
                .map(|n| n.to_string())
                .or_else(|| v.as_str().map(|s| s.to_string()))
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let title = item
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let artist = item
        .pointer("/publisher_metadata/artist")
        .and_then(|v| v.as_str())
        .or_else(|| item.pointer("/user/username").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();
    let duration_sec = (item.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0) / 1000.0).round();
    Some(ScCandidate {
        id,
        title,
        artist,
        duration_sec,
        page_url,
        transcoding_url,
        is_progressive,
    })
}

async fn resolve_transcoding(
    client: &Client,
    item: &ScCandidate,
    track_id: &str,
    score: i64,
    pinned: bool,
) -> Result<SourceMapping> {
    let data = fetch_sc_api(client, &item.transcoding_url, &[], false).await?;
    let stream_url = data
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if stream_url.is_empty() || !is_allowed_media_host(&stream_url) {
        return Err(anyhow!("Invalid SoundCloud stream URL"));
    }
    let content_type = if item.is_progressive {
        "audio/mpeg"
    } else {
        "audio/mp4"
    }
    .to_string();
    Ok(SourceMapping {
        track_id: track_id.to_string(),
        provider: "soundcloud".to_string(),
        video_id: item.id.clone(),
        page_url: item.page_url.clone(),
        stream_url,
        content_type,
        byte_len: 0,
        duration_sec: item.duration_sec,
        score,
        pinned,
        expires_at: now_sec() + 240,
        updated_at: now_ms(),
    })
}

pub async fn search_and_resolve<F>(
    client: &Client,
    track: &Track,
    query: &str,
    score_fn: F,
) -> Result<Option<SourceMapping>>
where
    F: Fn(&str, &str, f64, &Track) -> i64,
{
    let q: String = query.trim().chars().take(200).collect();
    if q.is_empty() {
        return Ok(None);
    }
    let data = fetch_sc_api(
        client,
        "/search/tracks",
        &[("q", q), ("limit", "12".to_string())],
        false,
    )
    .await?;
    let mut items: Vec<(i64, ScCandidate)> = data
        .get("collection")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(normalize_sc_item)
                .map(|c| {
                    let s = score_fn(&c.title, &c.artist, c.duration_sec, track);
                    (s, c)
                })
                .collect()
        })
        .unwrap_or_default();
    if items.is_empty() {
        return Ok(None);
    }
    items.sort_by(|a, b| b.0.cmp(&a.0));

    let track_dur = track.duration_sec;
    let best = items
        .iter()
        .find(|(s, c)| {
            *s >= 65
                && c.duration_sec > 0.0
                && (track_dur <= 0.0 || (c.duration_sec - track_dur).abs() <= 8.0)
        })
        .or_else(|| {
            items.iter().find(|(s, c)| {
                *s >= 55
                    && c.duration_sec > 0.0
                    && (track_dur <= 0.0 || (c.duration_sec - track_dur).abs() <= 14.0)
            })
        });
    let Some((score, cand)) = best else {
        return Ok(None);
    };
    let resolved = resolve_transcoding(client, cand, &track.id, *score, false).await?;
    Ok(Some(resolved))
}

pub fn is_item_playable(item: &Value) -> bool {
    if !item.get("streamable").and_then(|v| v.as_bool()).unwrap_or(false) {
        return false;
    }
    let policy = item.get("policy").and_then(|v| v.as_str()).unwrap_or("");
    if policy == "BLOCK" || policy == "SNIP" {
        return false;
    }
    pick_transcoding(item).is_some()
}

pub fn upgrade_artwork_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed
        .replace("-large.", "-t500x500.")
        .replace("-t200x200.", "-t500x500.")
        .replace("-t300x300.", "-t500x500.")
}

pub async fn search_tracks_catalog(
    client: &Client,
    query: &str,
    limit: usize,
    offset: usize,
) -> Result<Value> {
    let q: String = query.trim().chars().take(200).collect();
    if q.is_empty() {
        return Ok(serde_json::json!({ "collection": [] }));
    }
    let lim = limit.clamp(1, 30).to_string();
    let off = offset.to_string();
    fetch_sc_api(
        client,
        "/search/tracks",
        &[("q", q), ("limit", lim), ("offset", off)],
        false,
    )
    .await
}

pub async fn search_users_catalog(client: &Client, query: &str, limit: usize) -> Result<Value> {
    let q: String = query.trim().chars().take(200).collect();
    if q.is_empty() {
        return Ok(serde_json::json!({ "collection": [] }));
    }
    fetch_sc_api(
        client,
        "/search/users",
        &[("q", q), ("limit", limit.clamp(1, 15).to_string())],
        false,
    )
    .await
}

pub async fn fetch_user(client: &Client, user_id: i64) -> Result<Value> {
    fetch_sc_api(client, &format!("/users/{user_id}"), &[], false).await
}

pub async fn fetch_user_tracks(client: &Client, user_id: i64, limit: usize) -> Result<Value> {
    fetch_sc_api(
        client,
        &format!("/users/{user_id}/tracks"),
        &[("limit", limit.clamp(1, 50).to_string())],
        false,
    )
    .await
}

pub async fn fetch_user_tracks_next(client: &Client, next_href: &str) -> Result<Value> {
    let trimmed = next_href.trim();
    if !trimmed.starts_with("https://api-v2.soundcloud.com/") {
        return Err(anyhow!("Unsupported SoundCloud pagination URL"));
    }
    fetch_sc_api(client, trimmed, &[], false).await
}

pub async fn fetch_user_web_profiles(client: &Client, user_id: i64) -> Vec<String> {
    let mut urls = Vec::new();
    let res = match fetch_sc_api(
        client,
        &format!("/users/soundcloud:users:{user_id}/web-profiles"),
        &[],
        false,
    )
    .await
    {
        Ok(v) => Ok(v),
        Err(_) => {
            fetch_sc_api(client, &format!("/users/{user_id}/web-profiles"), &[], false).await
        }
    };
    if let Ok(Value::Array(arr)) = res {
        for item in arr {
            if let Some(u) = item.get("url").and_then(|v| v.as_str()) {
                let trimmed = u.trim();
                if !trimmed.is_empty() {
                    urls.push(trimmed.to_string());
                }
            }
        }
    }
    urls
}

pub async fn fetch_track_by_id(client: &Client, track_id: i64) -> Result<Value> {
    fetch_sc_api(client, &format!("/tracks/{track_id}"), &[], false).await
}

pub async fn fetch_tracks_by_ids(client: &Client, ids: &[i64]) -> Result<Vec<Value>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let joined = ids
        .iter()
        .take(50)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let val = fetch_sc_api(client, "/tracks", &[("ids", joined)], false).await?;
    Ok(val.as_array().cloned().unwrap_or_default())
}

pub async fn resolve_public_url(client: &Client, page_url: &str) -> Result<Value> {
    fetch_sc_api(
        client,
        "/resolve",
        &[("url", page_url.trim().to_string())],
        false,
    )
    .await
}

pub async fn search_candidates_for_resolver(
    client: &Client,
    query: &str,
    limit: usize,
) -> Result<Vec<ScCandidate>> {
    let data = search_tracks_catalog(client, query, limit, 0).await?;
    Ok(data
        .get("collection")
        .and_then(|c| c.as_array())
        .map(|arr| arr.iter().filter_map(normalize_sc_item).collect())
        .unwrap_or_default())
}

pub async fn resolve_track_id(
    client: &Client,
    sc_track_id: i64,
    track_id: &str,
    score: i64,
    pinned: bool,
) -> Result<SourceMapping> {
    let item = fetch_track_by_id(client, sc_track_id).await?;
    let normalized =
        normalize_sc_item(&item).ok_or_else(|| anyhow!("SoundCloud track is not streamable"))?;
    resolve_transcoding(client, &normalized, track_id, score, pinned).await
}

pub async fn resolve_page_url(
    client: &Client,
    page_url: &str,
    track_id: &str,
    score: i64,
    pinned: bool,
) -> Result<SourceMapping> {
    let item = fetch_sc_api(
        client,
        "/resolve",
        &[("url", page_url.to_string())],
        false,
    )
    .await?;
    let normalized =
        normalize_sc_item(&item).ok_or_else(|| anyhow!("SoundCloud track is not streamable"))?;
    resolve_transcoding(client, &normalized, track_id, score, pinned).await
}

pub fn parse_audio_playlist(text: &str, base: &str, expected_sec: f64) -> Result<Vec<String>> {
    if !text.starts_with("#EXTM3U")
        || !text.contains("#EXT-X-ENDLIST")
        || HLS_UNSUPPORTED_RE.is_match(text)
    {
        return Err(anyhow!("Unsupported audio playlist"));
    }
    let base_url = Url::parse(base)?;
    let mut urls = Vec::new();
    let mut duration = 0.0;
    let mut pending = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with("#EXT-X-MAP:") {
            let caps = HLS_MAP_RE
                .captures(line)
                .ok_or_else(|| anyhow!("Invalid MP4 initialization"))?;
            if !urls.is_empty() {
                return Err(anyhow!("Invalid MP4 initialization"));
            }
            let joined = base_url.join(&caps[1])?;
            if !is_allowed_media_host(joined.as_str()) {
                return Err(anyhow!("Unsupported media host"));
            }
            urls.push(joined.to_string());
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let sec_str = rest.split(',').next().unwrap_or("");
            let sec: f64 = sec_str.parse().unwrap_or(f64::NAN);
            if urls.is_empty() || pending || !sec.is_finite() || sec <= 0.0 {
                return Err(anyhow!("Invalid segment duration"));
            }
            duration += sec;
            pending = true;
        } else if !line.is_empty() && !line.starts_with('#') {
            if !pending || urls.len() >= 512 {
                return Err(anyhow!("Invalid audio segment"));
            }
            let joined = base_url.join(line)?;
            if !is_allowed_media_host(joined.as_str()) {
                return Err(anyhow!("Unsupported media host"));
            }
            urls.push(joined.to_string());
            pending = false;
        }
    }

    if pending
        || urls.len() < 2
        || expected_sec <= 0.0
        || (duration - expected_sec).abs() > 4.0
    {
        return Err(anyhow!("Incomplete audio playlist"));
    }
    Ok(urls)
}

async fn read_bounded(res: reqwest::Response, limit: usize) -> Result<Bytes> {
    if !res.status().is_success() {
        return Err(anyhow!("Audio HTTP {}", res.status().as_u16()));
    }
    let mut buf = Vec::new();
    let mut stream = res.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if buf.len() + chunk.len() > limit {
            return Err(anyhow!("Audio segment too large"));
        }
        buf.extend_from_slice(&chunk);
    }
    if buf.is_empty() {
        return Err(anyhow!("Empty audio segment"));
    }
    Ok(Bytes::from(buf))
}

pub async fn fetch_hls_segment(client: &Client, url: &str, limit: usize) -> Result<Bytes> {
    for attempt in 0..2 {
        match client.get(url).timeout(Duration::from_secs(9)).send().await {
            Ok(res) => match read_bounded(res, limit).await {
                Ok(b) => return Ok(b),
                Err(e) if attempt == 1 => return Err(e),
                Err(_) => continue,
            },
            Err(e) if attempt == 1 => return Err(e.into()),
            Err(_) => continue,
        }
    }
    Err(anyhow!("Segment fetch failed"))
}

pub enum SoundCloudStream {
    Direct(reqwest::Response),
    SegmentedHls {
        init: Bytes,
        first: Bytes,
        remaining_urls: Vec<String>,
    },
}

pub async fn load_soundcloud_audio(
    no_redirect_client: &Client,
    mapping: &SourceMapping,
    range_header: Option<&str>,
) -> Result<SoundCloudStream> {
    if !is_allowed_media_host(&mapping.stream_url) {
        return Err(anyhow!("Unsupported media host"));
    }
    let mut req = no_redirect_client
        .get(&mapping.stream_url)
        .timeout(Duration::from_secs(15));
    if let Some(r) = range_header {
        if mapping.content_type == "audio/mpeg" {
            req = req.header("Range", r);
        }
    }
    let res = req.send().await?;
    let ct = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    if !res.status().is_success() || !ct.contains("mpegurl") {
        return Ok(SoundCloudStream::Direct(res));
    }
    let text = String::from_utf8(read_bounded(res, 512 * 1024).await?.to_vec())?;
    let urls = parse_audio_playlist(&text, &mapping.stream_url, mapping.duration_sec)?;
    let (init, first) = tokio::try_join!(
        fetch_hls_segment(no_redirect_client, &urls[0], 128 * 1024),
        fetch_hls_segment(no_redirect_client, &urls[1], 1024 * 1024),
    )?;
    if init.len() < 8 || &init[4..8] != b"ftyp" {
        return Err(anyhow!("Invalid MP4 audio"));
    }
    Ok(SoundCloudStream::SegmentedHls {
        init,
        first,
        remaining_urls: urls[2..].to_vec(),
    })
}
