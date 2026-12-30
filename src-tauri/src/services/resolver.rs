use crate::db::MusicDb;
use crate::models::{AudioCacheEntry, SourceMapping, Track};
use crate::services::identity::{classify_version, versions_compatible};
use crate::services::prewarm::{
    PrewarmCache, PrewarmEntry, PREWARM_MAX_TRACKS, PREWARM_PREFIX_BYTES, RANGE_CHUNK_BYTES,
};
use crate::services::soundcloud::{
    self, fetch_hls_segment, load_soundcloud_audio, SoundCloudStream,
};
use crate::utils::media::range_header;
use crate::utils::{now_ms, now_sec};
use anyhow::{anyhow, Result};
use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderValue, Method, Response, StatusCode};
use bytes::{Bytes, BytesMut};
use dashmap::{DashMap, DashSet};
use futures_util::stream::{BoxStream, FuturesOrdered};
use futures_util::StreamExt;
use once_cell::sync::Lazy;
use regex::Regex;
use reqwest::Client;
use serde::Serialize;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{Notify, Semaphore};
use tokio_util::io::ReaderStream;
use unicode_normalization::UnicodeNormalization;
use url::Url;

const YTMUSIC_SEARCH_URL: &str = "https://music.youtube.com/youtubei/v1/search?prettyPrint=false";
const YT_PLAYER_URL: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";
const IOS_USER_AGENT: &str =
    "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)";
const ANDROID_USER_AGENT: &str = "com.google.android.youtube/20.10.38 (Linux; U; Android 14) gzip";
const VISIONOS_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const WEB_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const MAX_CACHE_FILE_BYTES: u64 = 80 * 1024 * 1024;
const BUDGET_BYTES: i64 = 2 * 1024 * 1024 * 1024;
pub const MIN_MATCH_SCORE: i64 = 50;

/// Strict deadline to receive the first real non-empty audio byte chunk (defeats zapret silent stalls without killing cold TLS handshakes).
const FIRST_AUDIO_BYTE_TIMEOUT_MS: u64 = 2200;
/// Short preference window for YouTube if SoundCloud finishes first while YouTube already got headers.
const YT_HEADER_PREFERENCE_MS: u64 = 120;
/// Max concurrent background pre-warm tasks (prevents HTTP 429 / IP bans).
const MAX_CONCURRENT_PREWARMS: usize = 4;
/// Parallel sliding-window Range chunk concurrency for bypassing zapret `wssize` single-conn throttle.
const RANGE_WINDOW_CONCURRENCY: usize = 2;

const UNWANTED_KEYWORDS: &[&str] = &[
    "live",
    "cover",
    "remix",
    "slowed",
    "sped up",
    "speed up",
    "nightcore",
    "8d",
    "karaoke",
    "instrumental",
    "concert",
    "tutorial",
    "reaction",
    "кавер",
    "лайв",
    "ремикс",
    "караоке",
    "концерт",
    "минусовка",
    "инструментал",
    "акустика",
    "замедленная",
    "ускоренная",
];

static YT_ID_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[\w-]{11}$").unwrap());
static DUR_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(?:(\d+):)?(\d{1,2}):(\d{2})$").unwrap());
static TOPIC_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\s-\s*topic$").unwrap());
static OFFICIAL_AUDIO_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\bofficial\s+audio\b").unwrap());
static OFFICIAL_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\bofficial\b").unwrap());
static CLEAN_TITLE_BRACKETS: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\s*[\(\[][^)\]]*(?:remaster|deluxe|version|edit|explicit|bonus|mono|stereo|anniversary|mix|feat\.|ft\.)[^)\]]*[\)\]]").unwrap()
});
static CLEAN_TITLE_DASH: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s+-\s+(?:remaster|single|radio edit|explicit).*$").unwrap());
static CONTENT_RANGE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^bytes\s+(\d+)-(\d+)/(\d+)$").unwrap());
static HOST_TOKEN_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[a-zA-Z0-9-]+$").unwrap());
static VISITOR_DATA_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#""(?:VISITOR_DATA|visitorData)"\s*:\s*"([^"]+)""#).unwrap());
static OPEN_RANGE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^bytes=(\d+)-$").unwrap());

fn yt_ua_for_url(url: &str) -> &'static str {
    if url.contains("c=VISIONOS") {
        VISIONOS_USER_AGENT
    } else {
        IOS_USER_AGENT
    }
}

fn parse_clen_from_url(url_str: &str) -> u64 {
    Url::parse(url_str)
        .ok()
        .and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "clen")
                .and_then(|(_, v)| v.parse::<u64>().ok())
        })
        .unwrap_or(0)
}

fn bound_yt_range(stream_url: &str, range_hdr: Option<&str>, byte_len_hint: i64) -> Option<String> {
    let total = if byte_len_hint > 0 {
        byte_len_hint as u64
    } else {
        parse_clen_from_url(stream_url)
    };
    if total == 0 {
        return range_hdr.map(|s| s.to_string());
    }
    match range_hdr {
        None => Some(format!("bytes=0-{}", total - 1)),
        Some(rh) => {
            if let Some(caps) = OPEN_RANGE_RE.captures(rh.trim()) {
                if let Ok(start) = caps[1].parse::<u64>() {
                    if start < total {
                        return Some(format!("bytes={start}-{}", total - 1));
                    }
                }
            }
            Some(rh.to_string())
        }
    }
}

fn normalize_for_match(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut prev_space = true;
    for ch in lower.nfkd() {
        if unicode_normalization::char::is_combining_mark(ch) {
            continue;
        }
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

fn tokenize(s: &str) -> Vec<String> {
    let n = normalize_for_match(s);
    if n.is_empty() {
        vec![]
    } else {
        n.split(' ').map(|t| t.to_string()).collect()
    }
}

fn has_keyword(lower_text: &str, kw: &str) -> bool {
    if lower_text.is_empty() {
        return false;
    }
    let norm = normalize_for_match(lower_text);
    let kw_norm = normalize_for_match(kw);
    if kw_norm.is_empty() {
        return false;
    }
    let padded = format!(" {norm} ");
    padded.contains(&format!(" {kw_norm} "))
}

pub fn score_candidate(cand_title: &str, cand_artist: &str, cand_dur: f64, track: &Track) -> i64 {
    let cand_title_norm = normalize_for_match(cand_title);
    let track_title_norm = normalize_for_match(&track.title);
    let cand_artist_norm = normalize_for_match(cand_artist);
    let track_artist_norm = normalize_for_match(&track.artist);

    let mut score = 0i64;
    if !track_title_norm.is_empty() && !cand_title_norm.is_empty() {
        if cand_title_norm == track_title_norm {
            score += 50;
        } else if cand_title_norm.contains(&track_title_norm)
            || track_title_norm.contains(&cand_title_norm)
        {
            score += 30;
        } else {
            let t_tokens = tokenize(&track_title_norm);
            let c_tokens: HashSet<String> = tokenize(&cand_title_norm).into_iter().collect();
            let hits = t_tokens.iter().filter(|t| c_tokens.contains(*t)).count();
            if !t_tokens.is_empty() {
                score += ((hits as f64 / t_tokens.len() as f64) * 35.0).round() as i64;
            }
        }
    }
    if !track_title_norm.is_empty() && score == 0 {
        return 0;
    }

    if !track_artist_norm.is_empty() {
        let combined_cand = format!("{cand_artist_norm} {cand_title_norm}")
            .trim()
            .to_string();
        if !cand_artist_norm.is_empty()
            && (cand_artist_norm == track_artist_norm
                || cand_artist_norm.contains(&track_artist_norm)
                || track_artist_norm.contains(&cand_artist_norm))
        {
            score += 35;
        } else if combined_cand.contains(&track_artist_norm) {
            score += 22;
        } else {
            let a_tokens = tokenize(&track_artist_norm);
            let c_tokens: HashSet<String> = tokenize(&combined_cand).into_iter().collect();
            let hits = a_tokens.iter().filter(|t| c_tokens.contains(*t)).count();
            if hits > 0 && !a_tokens.is_empty() {
                score += ((hits as f64 / a_tokens.len() as f64) * 20.0).round() as i64;
            } else {
                score -= 20;
            }
        }
    }

    if track.duration_sec > 0.0 && cand_dur > 0.0 {
        let diff = (cand_dur - track.duration_sec).abs();
        if diff <= 2.0 {
            score += 40;
        } else if diff <= 5.0 {
            score += 25;
        } else if diff <= 10.0 {
            score += 10;
        } else if diff > 25.0 {
            score -= 40;
        }
    }

    let track_ver = classify_version(&track.title);
    let cand_ver = classify_version(cand_title);
    if !versions_compatible(track_ver, cand_ver) {
        score -= 55;
    }

    let track_lower = format!("{} {}", track.title, track.artist).to_lowercase();
    let cand_lower = format!("{cand_title} {cand_artist}").to_lowercase();
    for kw in UNWANTED_KEYWORDS {
        if has_keyword(&cand_lower, kw) && !has_keyword(&track_lower, kw) {
            score -= 45;
        }
    }

    if TOPIC_RE.is_match(cand_artist) || OFFICIAL_AUDIO_RE.is_match(&cand_lower) {
        score += 15;
    } else if OFFICIAL_RE.is_match(&cand_lower) {
        score += 6;
    }
    score
}

pub fn is_acceptable_candidate(
    cand_title: &str,
    cand_artist: &str,
    cand_dur: f64,
    score_opt: Option<i64>,
    track: &Track,
) -> bool {
    let computed =
        score_opt.unwrap_or_else(|| score_candidate(cand_title, cand_artist, cand_dur, track));
    if computed < MIN_MATCH_SCORE {
        return false;
    }
    let track_title_norm = normalize_for_match(&track.title);
    let cand_title_norm = normalize_for_match(cand_title);
    if !track_title_norm.is_empty() && cand_title_norm.is_empty() {
        return false;
    }
    if track.duration_sec > 0.0 && cand_dur > 0.0 {
        let max_diff = (track.duration_sec * 0.25).max(30.0);
        if (cand_dur - track.duration_sec).abs() > max_diff {
            return false;
        }
    }
    // A strong artist match cannot turn a cover, remix, slowed/sped-up, or live take into the original.
    if !versions_compatible(classify_version(&track.title), classify_version(cand_title)) {
        return false;
    }
    let track_lower = format!("{} {}", track.title, track.artist).to_lowercase();
    let cand_lower = format!("{cand_title} {cand_artist}").to_lowercase();
    if UNWANTED_KEYWORDS.iter().any(|kw| {
        has_keyword(&cand_lower, kw) != has_keyword(&track_lower, kw)
    }) {
        return false;
    }
    true
}

fn clean_track_title(title: &str) -> String {
    let s1 = CLEAN_TITLE_BRACKETS.replace_all(title, "");
    let s2 = CLEAN_TITLE_DASH.replace_all(&s1, "");
    s2.split_whitespace().collect::<Vec<_>>().join(" ")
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

#[derive(Debug, Clone, Serialize)]
pub struct YtCandidate {
    #[serde(rename = "videoId")]
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration_sec: f64,
    pub thumbnail: String,
    pub score: i64,
    pub page_url: String,
    pub provider: String,
}

fn parse_ytmusic_item(renderer: &Value) -> Option<YtCandidate> {
    let video_id = renderer
        .pointer("/playlistItemData/videoId")
        .or_else(|| {
            renderer.pointer(
                "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId",
            )
        })
        .or_else(|| {
            renderer.pointer(
                "/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/navigationEndpoint/watchEndpoint/videoId",
            )
        })
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !YT_ID_RE.is_match(video_id) {
        return None;
    }

    let title = renderer
        .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs")
        .and_then(|v| v.as_array())
        .map(|runs| {
            runs.iter()
                .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
                .collect::<String>()
                .trim()
                .to_string()
        })
        .unwrap_or_default();

    let mut artist = String::new();
    let mut duration_sec = 0.0;
    if let Some(runs) = renderer
        .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs")
        .and_then(|v| v.as_array())
    {
        let mut artist_runs = Vec::new();
        let mut past_bullet = false;
        for run in runs {
            let text = run.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let trimmed = text.trim();
            let page_type = run
                .pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if page_type == "MUSIC_PAGE_TYPE_ARTIST" {
                if !trimmed.is_empty() {
                    artist_runs.push(trimmed.to_string());
                }
            } else if DUR_RE.is_match(trimmed) {
                duration_sec = parse_duration_sec(trimmed);
            } else if !past_bullet {
                if text.contains('•') {
                    past_bullet = true;
                } else if !trimmed.is_empty()
                    && !matches!(
                        trimmed.to_lowercase().as_str(),
                        "song" | "video" | "песня" | "видео"
                    )
                    && artist_runs.is_empty()
                {
                    artist_runs.push(trimmed.to_string());
                }
            }
        }
        if !artist_runs.is_empty() {
            artist = artist_runs.join(", ");
        } else {
            let joined: String = runs
                .iter()
                .filter_map(|r| r.get("text").and_then(|v| v.as_str()))
                .collect();
            for part in joined.split('•').map(|p| p.trim()).filter(|p| !p.is_empty()) {
                if DUR_RE.is_match(part) {
                    if duration_sec == 0.0 {
                        duration_sec = parse_duration_sec(part);
                    }
                } else if artist.is_empty()
                    && !matches!(
                        part.to_lowercase().as_str(),
                        "song" | "video" | "песня" | "видео"
                    )
                {
                    artist = part.to_string();
                }
            }
        }
    }

    let thumbnail = renderer
        .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    Some(YtCandidate {
        page_url: format!("https://www.youtube.com/watch?v={video_id}"),
        video_id: video_id.to_string(),
        title,
        artist,
        duration_sec,
        thumbnail,
        score: 0,
        provider: "youtube".to_string(),
    })
}

fn parse_expire_from_url(stream_url: &str) -> i64 {
    if let Ok(u) = Url::parse(stream_url) {
        for (k, v) in u.query_pairs() {
            if k == "expire" {
                if let Ok(exp) = v.parse::<i64>() {
                    if exp > 0 {
                        return exp;
                    }
                }
            }
        }
    }
    now_sec() + 5 * 3600
}

pub fn build_youtube_fallback_url(stream_url: &str) -> Option<String> {
    let u = Url::parse(stream_url).ok()?;
    let host = u.host_str()?;
    if !host.ends_with(".googlevideo.com") {
        return None;
    }
    let mut mn_val = String::new();
    let mut fvip_val = String::new();
    for (k, v) in u.query_pairs() {
        if k == "mn" {
            mn_val = v.to_string();
        } else if k == "fvip" {
            fvip_val = v.to_string();
        }
    }
    let mn: Vec<&str> = mn_val.split(',').filter(|s| !s.is_empty()).collect();
    if mn.len() < 2
        || !HOST_TOKEN_RE.is_match(mn[1])
        || fvip_val.is_empty()
        || !fvip_val.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let fb_host = format!("rr{fvip_val}---{}.googlevideo.com", mn[1]);
    if fb_host == host {
        return None;
    }
    let mut fb = u.clone();
    fb.set_host(Some(&fb_host)).ok()?;
    let pairs: Vec<(String, String)> = fb
        .query_pairs()
        .filter(|(k, _)| k != "fallback_count")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut qp = fb.query_pairs_mut();
        qp.clear();
        for (k, v) in pairs {
            qp.append_pair(&k, &v);
        }
        qp.append_pair("fallback_count", "1");
    }
    Some(fb.to_string())
}

fn is_googlevideo_url(url_str: &str) -> bool {
    Url::parse(url_str)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.ends_with(".googlevideo.com")))
        .unwrap_or(false)
}

fn mime_for_ext(ext: &str) -> &'static str {
    match ext.to_lowercase().as_str() {
        "webm" | "opus" => "audio/webm",
        "m4a" | "mp4" | "aac" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        _ => "audio/mp4",
    }
}

fn ext_for_mime(ct: &str) -> &'static str {
    let m = ct.to_lowercase();
    if m.contains("webm") {
        ".webm"
    } else if m.contains("mpeg") || m.contains("mp3") {
        ".mp3"
    } else if m.contains("ogg") {
        ".ogg"
    } else if m.contains("flac") {
        ".flac"
    } else if m.contains("wav") {
        ".wav"
    } else {
        ".m4a"
    }
}

fn cache_file_name_for(track_id: &str, content_type: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(track_id.as_bytes());
    let hash = hex::encode(hasher.finalize());
    format!("{hash}{}", ext_for_mime(content_type))
}

fn parse_total_from_content_range(val: &str) -> u64 {
    CONTENT_RANGE_RE
        .captures(val)
        .and_then(|c| c.get(3))
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0)
}

fn pick_best_yt_audio(data: &Value) -> Result<(String, String, i64, f64, i64)> {
    let status = data
        .pointer("/playabilityStatus/status")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if status != "OK" {
        let reason = data
            .pointer("/playabilityStatus/reason")
            .and_then(|v| v.as_str())
            .unwrap_or("YouTube stream unavailable");
        return Err(anyhow!("{reason}"));
    }
    let formats = data
        .pointer("/streamingData/adaptiveFormats")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("No audio adaptiveFormats returned"))?;
    let mut audio_formats: Vec<&Value> = formats
        .iter()
        .filter(|f| {
            let mime = f.get("mimeType").and_then(|v| v.as_str()).unwrap_or("");
            let url = f.get("url").and_then(|v| v.as_str()).unwrap_or("");
            mime.starts_with("audio/") && !url.is_empty()
        })
        .collect();
    if audio_formats.is_empty() {
        return Err(anyhow!("No audio adaptiveFormats returned"));
    }
    audio_formats.sort_by(|a, b| {
        // Prefer audio/mp4 (AAC/M4A, supported universally by both WebView2 & pure-Rust Symphonia)
        // over audio/webm, then highest bitrate.
        let pref = |v: &Value| {
            let m = v.get("mimeType").and_then(|x| x.as_str()).unwrap_or("");
            if m.starts_with("audio/mp4") {
                2
            } else if m.starts_with("audio/webm") {
                1
            } else {
                0
            }
        };
        let pa = pref(a);
        let pb = pref(b);
        if pa != pb {
            return pb.cmp(&pa);
        }
        let ba = a.get("bitrate").and_then(|x| x.as_i64()).unwrap_or(0);
        let bb = b.get("bitrate").and_then(|x| x.as_i64()).unwrap_or(0);
        bb.cmp(&ba)
    });
    let best = audio_formats[0];
    let url = best["url"].as_str().unwrap().to_string();
    let content_type = best["mimeType"]
        .as_str()
        .unwrap_or("audio/mp4")
        .split(';')
        .next()
        .unwrap_or("audio/mp4")
        .trim()
        .to_string();
    let byte_len = best
        .get("contentLength")
        .and_then(|v| v.as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| v.as_i64()))
        .unwrap_or(0);
    let dur_sec = best
        .get("approxDurationMs")
        .and_then(|v| v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64()))
        .map(|ms| ms / 1000.0)
        .unwrap_or(0.0);
    let expires_at = parse_expire_from_url(&url);
    Ok((url, content_type, byte_len, dur_sec, expires_at))
}

/// An upstream HTTP response verified to have delivered real non-empty audio bytes
/// within the strict First-Audio-Byte deadline.
pub struct VerifiedUpstream {
    pub status: reqwest::StatusCode,
    pub content_type: String,
    pub content_length: Option<u64>,
    pub content_range: Option<String>,
    pub first_chunk: Bytes,
    pub rest: Option<BoxStream<'static, std::result::Result<Bytes, reqwest::Error>>>,
    pub url: String,
}

enum RaceWinner {
    Direct {
        mapping: SourceMapping,
        upstream: VerifiedUpstream,
    },
    SegmentedHls {
        mapping: SourceMapping,
        init: Bytes,
        first: Bytes,
        remaining_urls: Vec<String>,
    },
}

/// Open an HTTP audio stream and verify that at least one real non-empty byte chunk
/// arrives within `first_byte_timeout_ms`. Defeats `zapret` / DPI silent-stall connections.
async fn open_verified_upstream(
    client: Client,
    url: String,
    method: reqwest::Method,
    range_hdr: Option<String>,
    user_agent: Option<&'static str>,
    first_byte_timeout_ms: u64,
    headers_ready: Option<Arc<AtomicBool>>,
) -> Result<VerifiedUpstream> {
    let deadline = Duration::from_millis(first_byte_timeout_ms.max(200));
    tokio::time::timeout(deadline, async move {
        let mut req = client.request(method.clone(), &url);
        if let Some(ua) = user_agent {
            req = req.header("User-Agent", ua);
        }
        if let Some(r) = range_hdr {
            req = req.header("Range", r);
        }
        let res = req.send().await?;
        let status = res.status();
        if !status.is_success() && status.as_u16() != 206 && status.as_u16() != 416 {
            return Err(anyhow!("Audio HTTP {}", status.as_u16()));
        }
        if let Some(flag) = headers_ready {
            flag.store(true, Ordering::Release);
        }
        let content_type = res
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(';').next().unwrap_or("audio/mp4").trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "audio/mp4".to_string());
        let content_length = res
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());
        let content_range = res
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        if method == reqwest::Method::HEAD || status.as_u16() == 416 {
            return Ok(VerifiedUpstream {
                status,
                content_type,
                content_length,
                content_range,
                first_chunk: Bytes::new(),
                rest: None,
                url,
            });
        }

        let mut stream: BoxStream<'static, std::result::Result<Bytes, reqwest::Error>> =
            Box::pin(res.bytes_stream());
        let mut first_chunk = Bytes::new();
        while let Some(item) = stream.next().await {
            let chunk = item?;
            if !chunk.is_empty() {
                first_chunk = chunk;
                break;
            }
        }
        if first_chunk.is_empty() {
            return Err(anyhow!("Upstream returned 0 audio bytes"));
        }
        Ok(VerifiedUpstream {
            status,
            content_type,
            content_length,
            content_range,
            first_chunk,
            rest: Some(stream),
            url,
        })
    })
    .await
    .map_err(|_| anyhow!("First audio byte timeout ({first_byte_timeout_ms} ms)"))?
}

/// Fetch a single byte range chunk (`bytes=start-end`) with optional `mn[1]` fallback.
async fn fetch_range_chunk_bytes(
    client: &Client,
    primary_url: &str,
    fallback_url: Option<&str>,
    is_youtube: bool,
    start: u64,
    end: u64,
    total: u64,
) -> Result<Bytes> {
    anyhow::ensure!(start <= end && end < total, "Invalid byte window");
    let expected = (end - start + 1) as usize;
    let mut buf = BytesMut::with_capacity(expected.min(512 * 1024));
    for attempt in 0..3 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(100 << (attempt - 1))).await;
        }
        let url = if attempt == 1 { fallback_url.unwrap_or(primary_url) } else { primary_url };
        let offset = start + buf.len() as u64;
        let result = tokio::time::timeout(Duration::from_secs(12), async {
            let mut req = client.get(url).header(header::RANGE, format!("bytes={offset}-{end}"));
            if is_youtube { req = req.header(header::USER_AGENT, yt_ua_for_url(url)); }
            let resp = req.send().await?;
            let valid = resp.status() == StatusCode::PARTIAL_CONTENT
                && resp.headers().get(header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| valid_content_range(v, offset, end, total))
                && resp.content_length().is_none_or(|len| len == end - offset + 1);
            anyhow::ensure!(valid, "Unexpected range response");
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let c = chunk?;
                anyhow::ensure!(buf.len() + c.len() <= expected, "Oversized range");
                buf.extend_from_slice(&c);
            }
            anyhow::ensure!(buf.len() == expected, "Incomplete range");
            Ok::<_, anyhow::Error>(())
        }).await;
        if matches!(result, Ok(Ok(()))) { return Ok(buf.freeze()); }
        if buf.len() == expected { buf.clear(); }
    }
    Err(anyhow!("STREAM_INTERRUPTED: incomplete range {start}-{end}/{total}"))
}

pub(crate) fn valid_content_range(value: &str, start: u64, end: u64, total: u64) -> bool {
    start <= end && end < total && CONTENT_RANGE_RE.captures(value.trim()).is_some_and(|c|
        c[1].parse().ok() == Some(start) && c[2].parse().ok() == Some(end)
            && c[3].parse().ok() == Some(total))
}

async fn fetch_range_chunk_owned(
    client: Client, primary_url: String, fallback_url: Option<String>,
    is_youtube: bool, start: u64, end: u64, total: u64,
) -> Result<Bytes> {
    fetch_range_chunk_bytes(&client, &primary_url, fallback_url.as_deref(),
        is_youtube, start, end, total).await
}

pub struct AudioResolver {
    pub db: Arc<MusicDb>,
    listener: bool,
    pub cache_dir: PathBuf,
    pub ytdlp: PathBuf,
    pub ffmpeg: PathBuf,
    pub client: Client,
    pub media_client: Client,
    pub direct_client: Client,
    pub no_redirect_client: Client,
    pub prewarm: Arc<PrewarmCache>,
    prewarm_sem: Arc<Semaphore>,
    cache_sem: Semaphore,
    queue_cache: tokio::sync::watch::Sender<HashSet<String>>,
    in_flight_prewarm: Arc<DashMap<String, Arc<Notify>>>,
    in_flight_cache: Arc<DashSet<String>>,
    slow_hosts: DashMap<String, i64>,
    yt_session_proxy: tokio::sync::Mutex<Option<(String, String, i64)>>,
    yt_session_direct: tokio::sync::Mutex<Option<(String, String, i64)>>,
    stopped: AtomicBool,
}

impl AudioResolver {
    pub fn new(
        db: Arc<MusicDb>,
        listener: bool,
        cache_dir: PathBuf,
        ytdlp: PathBuf,
        ffmpeg: PathBuf,
        client: Client,
        media_client: Client,
        no_redirect_client: Client,
    ) -> Arc<Self> {
        Arc::new(Self {
            db,
            listener,
            cache_dir,
            ytdlp,
            ffmpeg,
            client,
            media_client,
            direct_client: crate::services::build_direct_http_client(),
            no_redirect_client,
            prewarm: Arc::new(PrewarmCache::new(PREWARM_MAX_TRACKS)),
            prewarm_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_PREWARMS)),
            cache_sem: Semaphore::new(2),
            queue_cache: tokio::sync::watch::channel(HashSet::new()).0,
            in_flight_prewarm: Arc::new(DashMap::new()),
            in_flight_cache: Arc::new(DashSet::new()),
            slow_hosts: DashMap::new(),
            yt_session_proxy: tokio::sync::Mutex::new(None),
            yt_session_direct: tokio::sync::Mutex::new(None),
            stopped: AtomicBool::new(false),
        })
    }

    pub fn close(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    /// Background startup warmup: eagerly resolves SoundCloud `client_id` and warms up
    /// TLS + HTTP/2 connection pools for YouTube Music, YouTube, SoundCloud, and Deezer.
    pub fn spawn_startup_warmup(self: &Arc<Self>) {
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        let client = self.client.clone();
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let sc_cid = soundcloud::get_client_id(&client);
            let yt_music = client
                .head("https://music.youtube.com/")
                .header("User-Agent", WEB_USER_AGENT)
                .timeout(Duration::from_secs(4))
                .send();
            let yt_main = client
                .get("https://www.youtube.com/generate_204")
                .header("User-Agent", IOS_USER_AGENT)
                .timeout(Duration::from_secs(4))
                .send();
            let sc_api = client
                .head("https://api-v2.soundcloud.com/")
                .header("User-Agent", WEB_USER_AGENT)
                .timeout(Duration::from_secs(4))
                .send();
            let yt_direct_sess = me.get_yt_session(true);
            let _ = tokio::join!(sc_cid, yt_music, yt_main, sc_api, yt_direct_sess);
        });
    }

    fn is_slow_host(&self, url_str: &str) -> bool {
        let Ok(u) = Url::parse(url_str) else {
            return false;
        };
        let Some(host) = u.host_str() else {
            return false;
        };
        if let Some(entry) = self.slow_hosts.get(host) {
            if now_ms() < *entry {
                return true;
            }
            drop(entry);
            self.slow_hosts.remove(host);
        }
        false
    }

    fn mark_slow_host(&self, url_str: &str) {
        if let Ok(u) = Url::parse(url_str) {
            if let Some(host) = u.host_str() {
                if self.slow_hosts.len() >= 100 {
                    self.slow_hosts.clear();
                }
                self.slow_hosts
                    .insert(host.to_string(), now_ms() + 2 * 60 * 1000);
            }
        }
    }

    fn build_search_query(track: &Track, clean: bool) -> String {
        let title_raw = track.title.trim();
        let title = if clean {
            let c = clean_track_title(title_raw);
            if c.is_empty() {
                title_raw.to_string()
            } else {
                c
            }
        } else {
            title_raw.to_string()
        };
        let artist = track.artist.trim();
        match (artist.is_empty(), title.is_empty()) {
            (false, false) => format!("{artist} {title}"),
            (true, false) => title,
            (false, true) => artist.to_string(),
            (true, true) => String::new(),
        }
    }

    #[inline]
    fn is_catalog_source(source: &str) -> bool {
        matches!(source, "deezer" | "yandex" | "itunes")
    }

    #[inline]
    fn is_youtube_provider(provider: &str) -> bool {
        provider == "youtube" || provider == "youtube-direct"
    }

    #[inline]
    fn media_client_for(&self, provider: &str) -> &Client {
        if provider == "youtube-direct" {
            &self.direct_client
        } else {
            &self.media_client
        }
    }

    #[inline]
    fn is_soundcloud_track(track: &Track) -> bool {
        track.source == "soundcloud"
            || track.id.starts_with("sc:")
            || track.source_url.to_lowercase().contains("soundcloud.com")
    }

    #[inline]
    fn native_youtube_video_id(track: &Track) -> Option<String> {
        if let Some(vid) = track.id.strip_prefix("yt:") {
            if YT_ID_RE.is_match(vid) {
                return Some(vid.to_string());
            }
        }
        if track.source == "youtube" {
            if let Ok(u) = Url::parse(&track.source_url) {
                if let Some((_, v)) = u.query_pairs().find(|(k, _)| k == "v") {
                    if YT_ID_RE.is_match(&v) {
                        return Some(v.into_owned());
                    }
                }
            }
        }
        None
    }

    pub async fn search_yt_music(&self, query: &str) -> Result<Vec<YtCandidate>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(vec![]);
        }
        let res = self
            .client
            .post(YTMUSIC_SEARCH_URL)
            .header("User-Agent", WEB_USER_AGENT)
            .header("Origin", "https://music.youtube.com")
            .header("Referer", "https://music.youtube.com/")
            .json(&json!({
                "context": {
                    "client": {
                        "clientName": "WEB_REMIX",
                        "clientVersion": "1.20250101.01.00",
                        "hl": "ru",
                        "gl": "RU"
                    }
                },
                "query": q,
                "params": "EgWKAQIIAWoMEAMQBBAJEAoQBRAV"
            }))
            .timeout(Duration::from_secs(5))
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!("YT Music search HTTP {}", res.status().as_u16()));
        }
        let data: Value = res.json().await?;
        let mut renderers = Vec::new();
        collect_nodes(&data, "musicResponsiveListItemRenderer", &mut renderers);
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for r in renderers {
            if let Some(parsed) = parse_ytmusic_item(r) {
                if seen.insert(parsed.video_id.clone()) {
                    items.push(parsed);
                }
            }
        }
        if items.is_empty() {
            let mut watch_nodes = Vec::new();
            collect_nodes(&data, "watchEndpoint", &mut watch_nodes);
            for w in watch_nodes {
                if let Some(vid) = w.get("videoId").and_then(|v| v.as_str()) {
                    if YT_ID_RE.is_match(vid) && seen.insert(vid.to_string()) {
                        items.push(YtCandidate {
                            video_id: vid.to_string(),
                            title: String::new(),
                            artist: String::new(),
                            duration_sec: 0.0,
                            thumbnail: format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg"),
                            score: 0,
                            page_url: format!("https://www.youtube.com/watch?v={vid}"),
                            provider: "youtube".to_string(),
                        });
                        if items.len() >= 10 {
                            break;
                        }
                    }
                }
            }
        }
        Ok(items)
    }

    async fn resolve_ios_with(
        &self,
        client: &Client,
        video_id: &str,
    ) -> Result<(String, String, i64, f64, i64)> {
        let res = client
            .post(YT_PLAYER_URL)
            .header("User-Agent", IOS_USER_AGENT)
            .header("X-YouTube-Client-Name", "5")
            .header("X-YouTube-Client-Version", "20.10.4")
            .json(&json!({
                "videoId": video_id,
                "context": {
                    "client": {
                        "clientName": "IOS",
                        "clientVersion": "20.10.4",
                        "deviceMake": "Apple",
                        "deviceModel": "iPhone16,2",
                        "osName": "iPhone",
                        "osVersion": "18.3.2.22D82",
                        "hl": "en",
                        "gl": "US"
                    }
                }
            }))
            .timeout(Duration::from_millis(5000))
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!("YouTube IOS player HTTP {}", res.status().as_u16()));
        }
        pick_best_yt_audio(&res.json().await?)
    }

    async fn resolve_android_with(
        &self,
        client: &Client,
        video_id: &str,
    ) -> Result<(String, String, i64, f64, i64)> {
        let res = client
            .post(YT_PLAYER_URL)
            .header("User-Agent", ANDROID_USER_AGENT)
            .header("X-YouTube-Client-Name", "3")
            .header("X-YouTube-Client-Version", "20.10.38")
            .json(&json!({
                "videoId": video_id,
                "context": {
                    "client": {
                        "clientName": "ANDROID",
                        "clientVersion": "20.10.38",
                        "androidSdkVersion": 34,
                        "hl": "en",
                        "gl": "US"
                    }
                }
            }))
            .timeout(Duration::from_millis(5000))
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!(
                "YouTube ANDROID player HTTP {}",
                res.status().as_u16()
            ));
        }
        pick_best_yt_audio(&res.json().await?)
    }

    async fn get_yt_session(&self, direct: bool) -> Result<(String, String)> {
        let slot = if direct {
            &self.yt_session_direct
        } else {
            &self.yt_session_proxy
        };
        let mut guard = slot.lock().await;
        if let Some((ref cookies, ref visitor, exp)) = *guard {
            if now_ms() < exp {
                return Ok((cookies.clone(), visitor.clone()));
            }
        }
        let client = if direct {
            &self.direct_client
        } else {
            &self.client
        };
        let res = client
            .get("https://www.youtube.com/?hl=en")
            .header("User-Agent", WEB_USER_AGENT)
            .timeout(Duration::from_secs(5))
            .send()
            .await?;
        let cookies = res
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|s| s.split(';').next().map(str::trim))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        let html = res.text().await.unwrap_or_default();
        let visitor = VISITOR_DATA_RE
            .captures(&html)
            .and_then(|c| c.get(1).map(|m| m.as_str().to_string()))
            .unwrap_or_default();
        *guard = Some((cookies.clone(), visitor.clone(), now_ms() + 25 * 60 * 1000));
        Ok((cookies, visitor))
    }

    async fn resolve_visionos_with(
        &self,
        client: &Client,
        direct: bool,
        video_id: &str,
    ) -> Result<(String, String, i64, f64, i64)> {
        let (cookies, visitor_data) = self.get_yt_session(direct).await.unwrap_or_default();
        let mut req = client
            .post(YT_PLAYER_URL)
            .header("User-Agent", VISIONOS_USER_AGENT)
            .header("X-YouTube-Client-Name", "101")
            .header("X-YouTube-Client-Version", "1.02")
            .header("Origin", "https://www.youtube.com");
        if !cookies.is_empty() {
            req = req.header("Cookie", cookies);
        }
        if !visitor_data.is_empty() {
            req = req.header("X-Goog-Visitor-Id", visitor_data);
        }
        let res = req
            .json(&json!({
                "videoId": video_id,
                "context": {
                    "client": {
                        "clientName": "VISIONOS",
                        "clientVersion": "1.02",
                        "deviceMake": "Apple",
                        "deviceModel": "RealityDevice17,1",
                        "userAgent": VISIONOS_USER_AGENT,
                        "osName": "visionOS",
                        "osVersion": "26.5.23O471",
                        "hl": "en",
                        "timeZone": "UTC",
                        "utcOffsetMinutes": 0
                    }
                },
                "contentCheckOk": true,
                "racyCheckOk": true
            }))
            .timeout(Duration::from_millis(5000))
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!(
                "YouTube VISIONOS player HTTP {}",
                res.status().as_u16()
            ));
        }
        pick_best_yt_audio(&res.json().await?)
    }

    /// Try `VISIONOS 1.02` with cached visitor session first (avoids 2026 GVS `poToken` 403s
    /// past 260 KB), falling back to racing `IOS` and `ANDROID` if `VISIONOS` fails.
    async fn resolve_yt_innertube_with(
        &self,
        client: &Client,
        direct: bool,
        video_id: &str,
    ) -> Result<(String, String, i64, f64, i64)> {
        if let Ok(v) = self.resolve_visionos_with(client, direct, video_id).await {
            return Ok(v);
        }
        let ios_fut = self.resolve_ios_with(client, video_id);
        let android_fut = self.resolve_android_with(client, video_id);
        tokio::pin!(ios_fut);
        tokio::pin!(android_fut);

        tokio::select! {
            r1 = &mut ios_fut => {
                match r1 {
                    Ok(v) => Ok(v),
                    Err(_) => android_fut.await,
                }
            }
            r2 = &mut android_fut => {
                match r2 {
                    Ok(v) => Ok(v),
                    Err(_) => ios_fut.await,
                }
            }
        }
    }

    /// Try InnerTube via the configured/system client first; if blocked (e.g. VPN datacenter IP
    /// returning `LOGIN_REQUIRED`), automatically fall back to a direct `.no_proxy()` connection
    /// and tag the winning provider as `"youtube-direct"` so subsequent media fetches match the IP.
    async fn resolve_yt_innertube(
        &self,
        video_id: &str,
    ) -> Result<(String, String, i64, f64, i64, &'static str)> {
        if let Ok((url, ct, bl, dur, exp)) = self
            .resolve_yt_innertube_with(&self.client, false, video_id)
            .await
        {
            return Ok((url, ct, bl, dur, exp, "youtube"));
        }
        let (url, ct, bl, dur, exp) = self
            .resolve_yt_innertube_with(&self.direct_client, true, video_id)
            .await?;
        Ok((url, ct, bl, dur, exp, "youtube-direct"))
    }

    async fn resolve_with_ytdlp(
        &self,
        target: &str,
        provider: &str,
        mut score: i64,
        pinned: bool,
        match_track: Option<&Track>,
    ) -> Result<SourceMapping> {
        if !self.ytdlp.exists() {
            return Err(anyhow!("yt-dlp binary path is not configured"));
        }
        let fmt = if provider == "soundcloud" {
            "bestaudio[protocol=https]/bestaudio[protocol=m3u8_native][container=m4a_dash]"
        } else if self.listener {
            "bestaudio[protocol=https][ext=m4a]/bestaudio[protocol=https]"
        } else {
            "bestaudio[protocol=https]"
        };
        let mut args = vec![
            "--ignore-config".to_string(),
            "--no-warnings".to_string(),
            "--skip-download".to_string(),
            "--no-playlist".to_string(),
            "--socket-timeout".to_string(),
            "8".to_string(),
            "-f".to_string(),
            fmt.to_string(),
            "--retries".to_string(),
            "1".to_string(),
            "--extractor-retries".to_string(),
            "1".to_string(),
            "--dump-single-json".to_string(),
            "--".to_string(),
            target.to_string(),
        ];
        if provider == "soundcloud" {
            if let Ok(plugins) = std::env::var("YOUMP3_SEARCH_PLUGINS") {
                if !plugins.is_empty() {
                    let pos = args.len() - 3;
                    args.insert(pos, plugins);
                    args.insert(pos, "--plugin-dirs".to_string());
                }
            }
        }
        let mut cmd = Command::new(&self.ytdlp);
        #[cfg(windows)]
        {
            cmd.creation_flags(0x08000000);
        }
        cmd.args(&args).stdout(Stdio::piped()).stderr(Stdio::piped());
        let out = tokio::time::timeout(Duration::from_secs(20), cmd.output()).await??;
        if !out.status.success() {
            return Err(anyhow!("yt-dlp resolve failed"));
        }
        let raw: Value = serde_json::from_slice(&out.stdout)?;
        let info = raw
            .get("entries")
            .and_then(|e| e.as_array())
            .and_then(|a| a.first())
            .unwrap_or(&raw);
        if let Some(mt) = match_track {
            let title = info.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let artist = info
                .get("artist")
                .or_else(|| info.get("uploader"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let dur = info.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0);
            score = score_candidate(title, artist, dur, mt);
            if !is_acceptable_candidate(title, artist, dur, Some(score), mt)
                || score < 65
                || dur <= 0.0
                || (mt.duration_sec > 0.0 && (dur - mt.duration_sec).abs() > 8.0)
            {
                return Err(anyhow!("NO_ACCURATE_MATCH"));
            }
        }
        if info
            .get("format_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase()
            .contains("preview")
        {
            return Err(anyhow!("Only a preview is available"));
        }
        let stream_url = info
            .get("url")
            .or_else(|| info.pointer("/requested_formats/0/url"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if stream_url.is_empty() {
            return Err(anyhow!("yt-dlp returned no stream URL"));
        }
        let video_id = info
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let page_url = info
            .get("webpage_url")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                if provider == "youtube" && !video_id.is_empty() {
                    format!("https://www.youtube.com/watch?v={video_id}")
                } else {
                    target.to_string()
                }
            });
        let ext = info.get("ext").and_then(|v| v.as_str()).unwrap_or("m4a");
        let resolved_provider = if info
            .get("extractor_key")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase()
            .contains("soundcloud")
        {
            "soundcloud"
        } else {
            provider
        };
        Ok(SourceMapping {
            track_id: match_track.map(|t| t.id.clone()).unwrap_or_default(),
            provider: resolved_provider.to_string(),
            video_id,
            page_url,
            expires_at: if resolved_provider == "soundcloud" {
                now_sec() + 240
            } else {
                parse_expire_from_url(&stream_url)
            },
            stream_url,
            content_type: mime_for_ext(ext).to_string(),
            byte_len: info
                .get("filesize")
                .or_else(|| info.get("filesize_approx"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0),
            duration_sec: info.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0),
            score,
            pinned,
            updated_at: now_ms(),
        })
    }

    /// Parallel YouTube Music (`WEB_REMIX`) search: when cleaned title differs from raw title,
    /// fires both queries simultaneously and merges/scores candidates.
    async fn find_yt_candidates(&self, track: &Track) -> Vec<YtCandidate> {
        let query = Self::build_search_query(track, false);
        if query.is_empty() {
            return vec![];
        }
        let cleaned = Self::build_search_query(track, true);
        let mut by_id: HashMap<String, YtCandidate> = HashMap::new();

        if !cleaned.is_empty() && cleaned != query {
            let (r1, r2) = tokio::join!(
                self.search_yt_music(&query),
                self.search_yt_music(&cleaned)
            );
            for res in [r1, r2] {
                if let Ok(list) = res {
                    for mut c in list {
                        if !by_id.contains_key(&c.video_id) {
                            c.score = score_candidate(&c.title, &c.artist, c.duration_sec, track);
                            by_id.insert(c.video_id.clone(), c);
                        }
                    }
                }
            }
        } else if let Ok(list) = self.search_yt_music(&query).await {
            for mut c in list {
                c.score = score_candidate(&c.title, &c.artist, c.duration_sec, track);
                by_id.insert(c.video_id.clone(), c);
            }
        }

        let mut scored: Vec<YtCandidate> = by_id.into_values().collect();
        scored.sort_by(|a, b| b.score.cmp(&a.score));
        scored
    }

    async fn soundcloud_search_mapping(&self, track: &Track) -> Result<SourceMapping> {
        let query = Self::build_search_query(track, false);
        let cleaned = Self::build_search_query(track, true);
        let found = if !cleaned.is_empty() && cleaned != query {
            let f1 = soundcloud::search_and_resolve(&self.client, track, &query, score_candidate);
            let f2 = soundcloud::search_and_resolve(&self.client, track, &cleaned, score_candidate);
            tokio::pin!(f1);
            tokio::pin!(f2);
            tokio::select! {
                r1 = &mut f1 => {
                    match r1 {
                        Ok(Some(m)) => Some(m),
                        _ => f2.await.ok().flatten(),
                    }
                }
                r2 = &mut f2 => {
                    match r2 {
                        Ok(Some(m)) => Some(m),
                        _ => f1.await.ok().flatten(),
                    }
                }
            }
        } else {
            soundcloud::search_and_resolve(&self.client, track, &query, score_candidate)
                .await
                .ok()
                .flatten()
        };
        found.ok_or_else(|| anyhow!("Не найдена полная версия трека"))
    }

    async fn soundcloud_fallback(&self, track: &Track) -> Result<SourceMapping> {
        let m = self.soundcloud_search_mapping(track).await?;
        if let Some(cur) = self.db.get_mapping(&track.id) {
            if cur.pinned {
                return Ok(cur);
            }
        }
        Ok(self.db.save_mapping(&m))
    }

    /// Parallel race across primary and `mn[1]` `googlevideo.com` CDN nodes until the FIRST
    /// real non-empty audio byte chunk arrives within `first_byte_timeout_ms`.
    async fn fetch_yt_verified_race_with(
        &self,
        client: &Client,
        stream_url: &str,
        method: &Method,
        range_hdr: Option<&str>,
        first_byte_timeout_ms: u64,
        headers_ready: Option<Arc<AtomicBool>>,
    ) -> Result<VerifiedUpstream> {
        let req_method = if *method == Method::HEAD {
            reqwest::Method::HEAD
        } else {
            reqwest::Method::GET
        };
        let range_owned = bound_yt_range(stream_url, range_hdr, 0);
        let yt_ua = yt_ua_for_url(stream_url);

        let Some(fb_url) = build_youtube_fallback_url(stream_url) else {
            let res = open_verified_upstream(
                client.clone(),
                stream_url.to_string(),
                req_method,
                range_owned,
                Some(yt_ua),
                first_byte_timeout_ms,
                headers_ready,
            )
            .await;
            if res.is_err() {
                self.mark_slow_host(stream_url);
            }
            return res;
        };

        let primary_slow = self.is_slow_host(stream_url);
        let (first_url, second_url) = if primary_slow {
            (fb_url, stream_url.to_string())
        } else {
            (stream_url.to_string(), fb_url)
        };

        // Launch BOTH primary and mn[1] nodes in parallel to defeat silent DPI/zapret stalls immediately!
        let f1 = open_verified_upstream(
            client.clone(),
            first_url.clone(),
            req_method.clone(),
            range_owned.clone(),
            Some(yt_ua),
            first_byte_timeout_ms,
            headers_ready.clone(),
        );
        let f2 = open_verified_upstream(
            client.clone(),
            second_url.clone(),
            req_method,
            range_owned,
            Some(yt_ua),
            first_byte_timeout_ms,
            headers_ready,
        );
        tokio::pin!(f1);
        tokio::pin!(f2);

        tokio::select! {
            r1 = &mut f1 => {
                match r1 {
                    Ok(win) => Ok(win),
                    Err(_) => {
                        self.mark_slow_host(&first_url);
                        let r2 = f2.await;
                        if r2.is_err() {
                            self.mark_slow_host(&second_url);
                        }
                        r2
                    }
                }
            }
            r2 = &mut f2 => {
                match r2 {
                    Ok(win) => Ok(win),
                    Err(_) => {
                        self.mark_slow_host(&second_url);
                        let r1 = f1.await;
                        if r1.is_err() {
                            self.mark_slow_host(&first_url);
                        }
                        r1
                    }
                }
            }
        }
    }

    /// Open and verify a SoundCloud audio stream until real audio bytes arrive.
    async fn load_soundcloud_verified(
        &self,
        mapping: &SourceMapping,
        method: &Method,
        range_hdr: Option<&str>,
        first_byte_timeout_ms: u64,
    ) -> Result<RaceWinner> {
        let sc = tokio::time::timeout(
            Duration::from_millis((first_byte_timeout_ms * 4).max(4500)),
            load_soundcloud_audio(&self.no_redirect_client, mapping, range_hdr),
        )
        .await
        .map_err(|_| anyhow!("SoundCloud stream timeout"))??;

        match sc {
            SoundCloudStream::SegmentedHls {
                init,
                first,
                remaining_urls,
            } => Ok(RaceWinner::SegmentedHls {
                mapping: mapping.clone(),
                init,
                first,
                remaining_urls,
            }),
            SoundCloudStream::Direct(res) => {
                let status = res.status();
                if !status.is_success() && status.as_u16() != 206 && status.as_u16() != 416 {
                    return Err(anyhow!("SoundCloud HTTP {}", status.as_u16()));
                }
                let content_type = res
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.split(';').next().unwrap_or("audio/mpeg").trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        if mapping.content_type.is_empty() {
                            "audio/mpeg".to_string()
                        } else {
                            mapping.content_type.clone()
                        }
                    });
                let content_length = res
                    .headers()
                    .get("content-length")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok());
                let content_range = res
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());

                if *method == Method::HEAD || status.as_u16() == 416 {
                    return Ok(RaceWinner::Direct {
                        mapping: mapping.clone(),
                        upstream: VerifiedUpstream {
                            status,
                            content_type,
                            content_length,
                            content_range,
                            first_chunk: Bytes::new(),
                            rest: None,
                            url: mapping.stream_url.clone(),
                        },
                    });
                }

                let mut stream: BoxStream<'static, std::result::Result<Bytes, reqwest::Error>> =
                    Box::pin(res.bytes_stream());
                let first_chunk = tokio::time::timeout(
                    Duration::from_millis(first_byte_timeout_ms.max(900)),
                    async {
                        while let Some(item) = stream.next().await {
                            let chunk = item?;
                            if !chunk.is_empty() {
                                return Ok::<Bytes, anyhow::Error>(chunk);
                            }
                        }
                        Err(anyhow!("SoundCloud returned 0 bytes"))
                    },
                )
                .await
                .map_err(|_| anyhow!("SoundCloud first-byte timeout"))??;

                Ok(RaceWinner::Direct {
                    mapping: mapping.clone(),
                    upstream: VerifiedUpstream {
                        status,
                        content_type,
                        content_length,
                        content_range,
                        first_chunk,
                        rest: Some(stream),
                        url: mapping.stream_url.clone(),
                    },
                })
            }
        }
    }

    /// **All-At-Once Race (`tokio::select!`)** for a cold track:
    /// Simultaneously starts:
    ///   1. YouTube Music search (`WEB_REMIX`) -> parallel `IOS` + `ANDROID` InnerTube -> parallel
    ///      primary + `mn[1]` CDN nodes to first real audio byte (`900 ms`).
    ///   2. SoundCloud API v2 search + transcoding resolve -> first real audio byte.
    /// Picks the first source that delivers valid audio bytes (with a `120 ms` preference window
    /// for YouTube ONLY if YouTube already received response headers), dropping all other branches.
    async fn race_all_sources(
        &self,
        track: &Track,
        method: &Method,
        range_hdr: Option<&str>,
    ) -> Result<RaceWinner, (StatusCode, String)> {
        let yt_headers_ready = Arc::new(AtomicBool::new(false));
        let yt_rejected = Arc::new(AtomicBool::new(false));

        let yt_headers_flag = yt_headers_ready.clone();
        let yt_rej_flag = yt_rejected.clone();

        let yt_branch = async {
            let yt_cands = self.find_yt_candidates(track).await;
            let acceptable: Vec<YtCandidate> = yt_cands
                .iter()
                .filter(|c| {
                    is_acceptable_candidate(
                        &c.title,
                        &c.artist,
                        c.duration_sec,
                        Some(c.score),
                        track,
                    )
                })
                .cloned()
                .collect();
            if !yt_cands.is_empty() && acceptable.is_empty() {
                yt_rej_flag.store(true, Ordering::Release);
            }
            for cand in acceptable.iter().take(3) {
                if let Ok((url, ct, bl, dur, exp, provider)) =
                    self.resolve_yt_innertube(&cand.video_id).await
                {
                    if let Ok(upstream) = self
                        .fetch_yt_verified_race_with(
                            self.media_client_for(provider),
                            &url,
                            method,
                            range_hdr,
                            FIRST_AUDIO_BYTE_TIMEOUT_MS,
                            Some(yt_headers_flag.clone()),
                        )
                        .await
                    {
                        let mapping = SourceMapping {
                            track_id: track.id.clone(),
                            provider: provider.into(),
                            video_id: cand.video_id.clone(),
                            page_url: cand.page_url.clone(),
                            stream_url: upstream.url.clone(),
                            content_type: ct,
                            byte_len: bl,
                            duration_sec: if dur > 0.0 {
                                dur
                            } else if cand.duration_sec > 0.0 {
                                cand.duration_sec
                            } else {
                                track.duration_sec
                            },
                            score: cand.score,
                            pinned: false,
                            expires_at: exp,
                            updated_at: now_ms(),
                        };
                        return Ok::<RaceWinner, anyhow::Error>(RaceWinner::Direct {
                            mapping,
                            upstream,
                        });
                    }
                }
            }
            Err(anyhow!("YouTube race branch failed"))
        };

        let sc_branch = async {
            let sc_m = self.soundcloud_search_mapping(track).await?;
            self.load_soundcloud_verified(&sc_m, method, range_hdr, FIRST_AUDIO_BYTE_TIMEOUT_MS)
                .await
        };

        tokio::pin!(yt_branch);
        tokio::pin!(sc_branch);

        let winner_opt: Option<RaceWinner> = tokio::select! {
            yt_res = &mut yt_branch => {
                match yt_res {
                    Ok(win) => Some(win),
                    Err(_) => sc_branch.await.ok(),
                }
            }
            sc_res = &mut sc_branch => {
                match sc_res {
                    Ok(sc_win) => {
                        // Only wait up to 120ms for YouTube if YouTube already received HTTP headers
                        if yt_headers_ready.load(Ordering::Acquire) {
                            match tokio::time::timeout(
                                Duration::from_millis(YT_HEADER_PREFERENCE_MS),
                                &mut yt_branch,
                            )
                            .await
                            {
                                Ok(Ok(yt_win)) => Some(yt_win),
                                _ => Some(sc_win),
                            }
                        } else {
                            Some(sc_win)
                        }
                    }
                    Err(_) => yt_branch.await.ok(),
                }
            }
        };

        if let Some(winner) = winner_opt {
            // Persist winning mapping unless a pinned mapping exists
            let win_mapping = match &winner {
                RaceWinner::Direct { mapping, .. } => mapping,
                RaceWinner::SegmentedHls { mapping, .. } => mapping,
            };
            let is_pinned = self
                .db
                .get_mapping(&track.id)
                .map(|m| m.pinned)
                .unwrap_or(false);
            if !is_pinned {
                self.db.save_mapping(win_mapping);
            }
            return Ok(winner);
        }

        // Last-resort yt-dlp fallback
        let q = Self::build_search_query(track, true);
        if !q.is_empty() {
            match self
                .resolve_with_ytdlp(&format!("ytsearch1:{q}"), "youtube", 0, false, Some(track))
                .await
            {
                Ok(mut m) => {
                    m.track_id = track.id.clone();
                    let saved = self.db.save_mapping(&m);
                    if let Ok(upstream) = self
                        .fetch_yt_verified_race_with(
                            self.media_client_for(&saved.provider),
                            &saved.stream_url,
                            method,
                            range_hdr,
                            1800,
                            None,
                        )
                        .await
                    {
                        return Ok(RaceWinner::Direct {
                            mapping: saved,
                            upstream,
                        });
                    }
                }
                Err(e) if e.to_string().contains("NO_ACCURATE_MATCH") => {
                    yt_rejected.store(true, Ordering::Release);
                }
                Err(_) => {}
            }
        }

        if yt_rejected.load(Ordering::Acquire) {
            Err((
                StatusCode::UNPROCESSABLE_ENTITY,
                "Не найдена точная аудиозапись для этого трека".into(),
            ))
        } else {
            Err((StatusCode::BAD_GATEWAY, "Трек сейчас недоступен".into()))
        }
    }

    pub async fn resolve_track(&self, track: &Track, refresh: bool) -> Result<SourceMapping> {
        let existing = self.db.get_mapping(&track.id);
        if !refresh {
            if let Some(ex) = &existing {
                if !ex.stream_url.is_empty() && ex.expires_at > now_sec() + 30 {
                    return Ok(ex.clone());
                }
            }
        }

        let sc = Self::is_soundcloud_track(track);
        if let Some(pinned) = existing
            .filter(|m| m.pinned && (!m.page_url.is_empty() || !m.video_id.is_empty()))
        {
            let pinned_page = if pinned.page_url.is_empty() && !pinned.video_id.is_empty() {
                format!("https://www.youtube.com/watch?v={}", pinned.video_id)
            } else {
                pinned.page_url.clone()
            };
            if Self::is_youtube_provider(&pinned.provider) && !pinned.video_id.is_empty() {
                if let Ok((url, ct, bl, dur, exp, provider)) =
                    self.resolve_yt_innertube(&pinned.video_id).await
                {
                    return Ok(self.db.save_mapping(&SourceMapping {
                        track_id: track.id.clone(),
                        provider: provider.into(),
                        video_id: pinned.video_id,
                        page_url: pinned_page,
                        stream_url: url,
                        content_type: ct,
                        byte_len: bl,
                        duration_sec: if dur > 0.0 { dur } else { pinned.duration_sec },
                        score: if pinned.score > 0 { pinned.score } else { 100 },
                        pinned: true,
                        expires_at: exp,
                        updated_at: now_ms(),
                    }));
                }
            }
            if pinned.provider == "soundcloud" || sc {
                if !pinned_page.is_empty() {
                    if let Ok(m) = soundcloud::resolve_page_url(
                        &self.client,
                        &pinned_page,
                        &track.id,
                        if pinned.score > 0 { pinned.score } else { 100 },
                        true,
                    )
                    .await
                    {
                        return Ok(self.db.save_mapping(&m));
                    }
                }
                if let Ok(sc_id) = pinned.video_id.parse::<i64>() {
                    if let Ok(m) = soundcloud::resolve_track_id(
                        &self.client,
                        sc_id,
                        &track.id,
                        if pinned.score > 0 { pinned.score } else { 100 },
                        true,
                    )
                    .await
                    {
                        return Ok(self.db.save_mapping(&m));
                    }
                }
            }
            // Never silently switch to a different recording/version when a pinned source fails.
            let mut m = self
                .resolve_with_ytdlp(
                    &pinned_page,
                    &pinned.provider,
                    if pinned.score > 0 { pinned.score } else { 100 },
                    true,
                    None,
                )
                .await
                .map_err(|_| anyhow!("Выбранный источник временно недоступен"))?;
            m.track_id = track.id.clone();
            m.pinned = true;
            return Ok(self.db.save_mapping(&m));
        }

        // Direct native YouTube Music / YouTube recording: play THIS EXACT videoId, never substitute another version.
        if let Some(vid) = Self::native_youtube_video_id(track) {
            let page_url = if !track.source_url.is_empty() {
                track.source_url.clone()
            } else {
                format!("https://www.youtube.com/watch?v={vid}")
            };
            if let Ok((url, ct, bl, dur, exp, provider)) = self.resolve_yt_innertube(&vid).await {
                return Ok(self.db.save_mapping(&SourceMapping {
                    track_id: track.id.clone(),
                    provider: provider.into(),
                    video_id: vid,
                    page_url,
                    stream_url: url,
                    content_type: ct,
                    byte_len: bl,
                    duration_sec: if dur > 0.0 { dur } else { track.duration_sec },
                    score: 100,
                    pinned: false,
                    expires_at: exp,
                    updated_at: now_ms(),
                }));
            }
            let mut m = self
                .resolve_with_ytdlp(&page_url, "youtube", 100, false, None)
                .await?;
            m.track_id = track.id.clone();
            return Ok(self.db.save_mapping(&m));
        }

        // Direct native SoundCloud recording: play THIS EXACT SoundCloud track, never substitute another version.
        if sc {
            if let Some(sc_num) = track
                .id
                .strip_prefix("sc:")
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|&n| n > 0)
            {
                if let Ok(m) =
                    soundcloud::resolve_track_id(&self.client, sc_num, &track.id, 100, false).await
                {
                    return Ok(self.db.save_mapping(&m));
                }
            }
            if !track.source_url.is_empty() {
                if let Ok(m) = soundcloud::resolve_page_url(
                    &self.client,
                    &track.source_url,
                    &track.id,
                    100,
                    false,
                )
                .await
                {
                    return Ok(self.db.save_mapping(&m));
                }
                let mut m = self
                    .resolve_with_ytdlp(&track.source_url, "soundcloud", 100, false, None)
                    .await?;
                m.track_id = track.id.clone();
                return Ok(self.db.save_mapping(&m));
            }
            return Err(anyhow!("Запись SoundCloud недоступна для воспроизведения"));
        }

        let query = Self::build_search_query(track, false);
        if query.is_empty() {
            if !track.source_url.is_empty() {
                let mut m = self
                    .resolve_with_ytdlp(&track.source_url, "youtube", 0, false, None)
                    .await?;
                m.track_id = track.id.clone();
                return Ok(self.db.save_mapping(&m));
            }
            return Err(anyhow!("Cannot resolve track without title/artist or source_url"));
        }

        let scored = self.find_yt_candidates(track).await;
        let mut rejected = false;
        for cand in scored.iter().take(3) {
            if !is_acceptable_candidate(
                &cand.title,
                &cand.artist,
                cand.duration_sec,
                Some(cand.score),
                track,
            ) {
                rejected = true;
                continue;
            }
            if let Ok((url, ct, bl, dur, exp, provider)) =
                self.resolve_yt_innertube(&cand.video_id).await
            {
                let mapping = SourceMapping {
                    track_id: track.id.clone(),
                    provider: provider.into(),
                    video_id: cand.video_id.clone(),
                    page_url: cand.page_url.clone(),
                    stream_url: url,
                    content_type: ct,
                    byte_len: bl,
                    duration_sec: if dur > 0.0 {
                        dur
                    } else if cand.duration_sec > 0.0 {
                        cand.duration_sec
                    } else {
                        track.duration_sec
                    },
                    score: cand.score,
                    pinned: false,
                    expires_at: exp,
                    updated_at: now_ms(),
                };
                return Ok(self.db.save_mapping(&mapping));
            }
        }

        if Self::is_catalog_source(&track.source) {
            if let Ok(m) = self.soundcloud_fallback(track).await {
                return Ok(m);
            }
        }

        if let Ok(mut m) = self
            .resolve_with_ytdlp(&format!("ytsearch1:{query}"), "youtube", 0, false, Some(track))
            .await
        {
            m.track_id = track.id.clone();
            return Ok(self.db.save_mapping(&m));
        }

        if rejected {
            Err(anyhow!("NO_ACCURATE_MATCH"))
        } else {
            Err(anyhow!("Трек сейчас недоступен"))
        }
    }

    pub async fn list_candidates(&self, track: &Track) -> Result<Vec<YtCandidate>> {
        let query = Self::build_search_query(track, false);
        if query.is_empty() {
            return Ok(vec![]);
        }
        let (yt_res, sc_res) = tokio::join!(
            self.search_yt_music(&query),
            soundcloud::search_candidates_for_resolver(&self.client, &query, 8)
        );
        let mut list: Vec<YtCandidate> = Vec::new();
        if let Ok(yt_items) = yt_res {
            for mut c in yt_items {
                c.score = score_candidate(&c.title, &c.artist, c.duration_sec, track);
                list.push(c);
            }
            if let Ok(sc_items) = sc_res {
                for sc in sc_items {
                    let score = score_candidate(&sc.title, &sc.artist, sc.duration_sec, track);
                    list.push(YtCandidate {
                        video_id: sc.id,
                        title: sc.title,
                        artist: sc.artist,
                        duration_sec: sc.duration_sec,
                        thumbnail: String::new(),
                        score,
                        page_url: sc.page_url,
                        provider: "soundcloud".to_string(),
                    });
                }
            }
        } else {
            if let Ok(sc_items) = sc_res {
                for sc in sc_items {
                    let score = score_candidate(&sc.title, &sc.artist, sc.duration_sec, track);
                    list.push(YtCandidate {
                        video_id: sc.id,
                        title: sc.title,
                        artist: sc.artist,
                        duration_sec: sc.duration_sec,
                        thumbnail: String::new(),
                        score,
                        page_url: sc.page_url,
                        provider: "soundcloud".to_string(),
                    });
                }
            }
            if list.is_empty() {
                if let Err(e) = yt_res {
                    return Err(e);
                }
            }
        }
        list.sort_by(|a, b| b.score.cmp(&a.score));
        list.truncate(10);
        Ok(list)
    }

    async fn remove_disk_cache_for_track(&self, track_id: &str) {
        self.prewarm.remove(track_id);
        if let Some(cached) = self.db.get_audio_cache(track_id) {
            let _ = fs::remove_file(self.cache_dir.join(&cached.file_name)).await;
            self.db.delete_audio_cache(track_id);
        }
    }

    pub async fn set_override(&self, track: &Track, body: &Value) -> Result<SourceMapping> {
        let provider = body
            .get("provider")
            .and_then(|v| v.as_str())
            .unwrap_or("youtube");
        let video_id = body
            .get("videoId")
            .or_else(|| body.get("video_id"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let page_url = body
            .get("page_url")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                if !video_id.is_empty() {
                    format!("https://www.youtube.com/watch?v={video_id}")
                } else {
                    track.source_url.clone()
                }
            });
        if page_url.is_empty() {
            return Err(anyhow!("Candidate page_url or videoId is required"));
        }
        let score = body.get("score").and_then(|v| v.as_i64()).unwrap_or(100);
        let mapping = if Self::is_youtube_provider(provider) && !video_id.is_empty() {
            if let Ok((url, ct, bl, dur, exp, resolved_provider)) =
                self.resolve_yt_innertube(video_id).await
            {
                SourceMapping {
                    track_id: track.id.clone(),
                    provider: resolved_provider.into(),
                    video_id: video_id.to_string(),
                    page_url,
                    stream_url: url,
                    content_type: ct,
                    byte_len: bl,
                    duration_sec: if dur > 0.0 { dur } else { track.duration_sec },
                    score,
                    pinned: true,
                    expires_at: exp,
                    updated_at: now_ms(),
                }
            } else {
                let mut m = self
                    .resolve_with_ytdlp(&page_url, provider, score, true, None)
                    .await?;
                m.track_id = track.id.clone();
                m.pinned = true;
                m
            }
        } else if provider == "soundcloud" {
            if let Ok(m) =
                soundcloud::resolve_page_url(&self.client, &page_url, &track.id, score, true).await
            {
                m
            } else if let Ok(sc_id) = video_id.parse::<i64>() {
                soundcloud::resolve_track_id(&self.client, sc_id, &track.id, score, true)
                    .await
                    .or(self.resolve_with_ytdlp(&page_url, provider, score, true, None).await)?
            } else {
                let mut m = self
                    .resolve_with_ytdlp(&page_url, provider, score, true, None)
                    .await?;
                m.track_id = track.id.clone();
                m.pinned = true;
                m
            }
        } else {
            let mut m = self
                .resolve_with_ytdlp(&page_url, provider, score, true, None)
                .await?;
            m.track_id = track.id.clone();
            m.pinned = true;
            m
        };
        let _ = self.db.upsert_track(track);
        let saved = self.db.save_mapping(&mapping);
        self.remove_disk_cache_for_track(&track.id).await;
        Ok(saved)
    }

    /// Pre-warm a track into the RAM ring buffer (`PrewarmCache`): resolves the fastest
    /// working source and downloads the first **256 KiB** (~6–8 s) of real audio bytes into RAM.
    async fn prewarm_single_track(self: &Arc<Self>, track: Track) {
        if self.stopped.load(Ordering::SeqCst)
            || self.db.get_audio_cache(&track.id).is_some()
            || self.prewarm.contains_valid(&track.id)
        {
            return;
        }

        let notify = Arc::new(Notify::new());
        match self.in_flight_prewarm.entry(track.id.clone()) {
            dashmap::mapref::entry::Entry::Occupied(_) => return,
            dashmap::mapref::entry::Entry::Vacant(slot) => { slot.insert(notify.clone()); }
        }
        let _guard = scopeguard_cleanup(self.in_flight_prewarm.clone(), track.id.clone(), notify);

        let Ok(_permit) = self.prewarm_sem.acquire().await else {
            return;
        };
        if self.stopped.load(Ordering::SeqCst) || self.prewarm.contains_valid(&track.id) {
            return;
        }

        let prefix_range = format!("bytes=0-{}", PREWARM_PREFIX_BYTES - 1);
        let existing = self.db.get_mapping(&track.id);
        let allow_race = Self::is_catalog_source(&track.source)
            && !existing.as_ref().map(|e| e.pinned).unwrap_or(false);

        // Try existing mapping first, otherwise race all sources
        let mut winner: Option<RaceWinner> = None;
        if let Some(ex) = existing
            .as_ref()
            .filter(|e| !e.stream_url.is_empty() && e.expires_at > now_sec() + 30)
        {
            if ex.provider == "soundcloud" {
                winner = self
                    .load_soundcloud_verified(
                        ex,
                        &Method::GET,
                        Some(&prefix_range),
                        FIRST_AUDIO_BYTE_TIMEOUT_MS,
                    )
                    .await
                    .ok();
            } else if let Ok(up) = self
                .fetch_yt_verified_race_with(
                    self.media_client_for(&ex.provider),
                    &ex.stream_url,
                    &Method::GET,
                    Some(&prefix_range),
                    FIRST_AUDIO_BYTE_TIMEOUT_MS,
                    None,
                )
                .await
            {
                let mut m = ex.clone();
                if up.url != m.stream_url {
                    m.stream_url = up.url.clone();
                    m = self.db.save_mapping(&m);
                }
                winner = Some(RaceWinner::Direct {
                    mapping: m,
                    upstream: up,
                });
            }
        }

        if winner.is_none() {
            if allow_race {
                winner = self
                    .race_all_sources(&track, &Method::GET, Some(&prefix_range))
                    .await
                    .ok();
            } else if let Ok(m) = self.resolve_track(&track, false).await {
                if m.provider == "soundcloud" {
                    winner = self
                        .load_soundcloud_verified(
                            &m,
                            &Method::GET,
                            Some(&prefix_range),
                            FIRST_AUDIO_BYTE_TIMEOUT_MS,
                        )
                        .await
                        .ok();
                } else if let Ok(up) = self
                    .fetch_yt_verified_race_with(
                        self.media_client_for(&m.provider),
                        &m.stream_url,
                        &Method::GET,
                        Some(&prefix_range),
                        FIRST_AUDIO_BYTE_TIMEOUT_MS,
                        None,
                    )
                    .await
                {
                    winner = Some(RaceWinner::Direct {
                        mapping: m,
                        upstream: up,
                    });
                }
            }
        }

        let Some(win) = winner else {
            return;
        };

        match win {
            RaceWinner::SegmentedHls {
                mapping,
                init,
                first,
                remaining_urls,
            } => {
                let mut combined = BytesMut::with_capacity(init.len() + first.len());
                combined.extend_from_slice(&init);
                combined.extend_from_slice(&first);
                let is_complete = remaining_urls.is_empty();
                self.prewarm.put(PrewarmEntry {
                    track_id: track.id.clone(),
                    mapping,
                    content_type: "audio/mp4".into(),
                    total_len: if is_complete {
                        combined.len() as u64
                    } else {
                        0
                    },
                    prefix: combined.freeze(),
                    is_complete,
                    supports_range: false,
                    hls_remaining: Some(remaining_urls),
                    created_at_ms: now_ms(),
                });
            }
            RaceWinner::Direct { mapping, upstream } => {
                let total_len = upstream
                    .content_range
                    .as_deref()
                    .map(parse_total_from_content_range)
                    .filter(|&n| n > 0)
                    .or(upstream.content_length)
                    .unwrap_or(mapping.byte_len.max(0) as u64);
                let supports_range = upstream.status == StatusCode::PARTIAL_CONTENT;
                if supports_range && !upstream.content_range.as_deref().is_some_and(|cr|
                    valid_content_range(cr, 0, total_len.min(PREWARM_PREFIX_BYTES as u64).saturating_sub(1), total_len))
                { return; }
                let mut buf = BytesMut::with_capacity(PREWARM_PREFIX_BYTES);
                buf.extend_from_slice(&upstream.first_chunk);
                let mut hit_eof = false;
                if buf.len() < PREWARM_PREFIX_BYTES {
                    if let Some(mut rest) = upstream.rest {
                        let _ = tokio::time::timeout(Duration::from_secs(4), async {
                            while buf.len() < PREWARM_PREFIX_BYTES {
                                match rest.next().await {
                                    Some(Ok(chunk)) => {
                                        let need = PREWARM_PREFIX_BYTES - buf.len();
                                        if chunk.len() >= need {
                                            buf.extend_from_slice(&chunk[..need]);
                                            break;
                                        }
                                        buf.extend_from_slice(&chunk);
                                    }
                                    Some(Err(_)) => break,
                                    None => {
                                        hit_eof = true;
                                        break;
                                    }
                                }
                            }
                        })
                        .await;
                    } else {
                        hit_eof = true;
                    }
                }
                if !buf.is_empty() {
                    let prefix = buf.freeze();
                    let is_complete = (total_len > 0 && prefix.len() as u64 == total_len)
                        || (total_len == 0 && hit_eof && upstream.status.as_u16() == 200);
                    let ct = if upstream.content_type.is_empty() {
                        mapping.content_type.clone()
                    } else {
                        upstream.content_type
                    };
                    self.prewarm.put(PrewarmEntry {
                        track_id: track.id.clone(),
                        mapping,
                        content_type: ct,
                        total_len: if total_len > 0 {
                            total_len
                        } else if is_complete {
                            prefix.len() as u64
                        } else {
                            0
                        },
                        prefix,
                        is_complete,
                        supports_range,
                        hls_remaining: None,
                        created_at_ms: now_ms(),
                    });
                }
            }
        }
    }

    pub fn prepare_tracks(self: &Arc<Self>, tracks: Vec<Track>, full_ids: Option<HashSet<String>>) {
        if let Some(ids) = full_ids { self.queue_cache.send_replace(ids); }
        if self.stopped.load(Ordering::SeqCst) || tracks.is_empty() {
            return;
        }
        let batch: Vec<Track> = tracks
            .into_iter()
            .filter(|t| !t.id.is_empty() || t.deezer_id > 0)
            .take(6)
            .map(|mut t| {
                if t.id.is_empty() && t.deezer_id > 0 {
                    t.id = format!("dz:{}", t.deezer_id);
                }
                t
            })
            .collect();
        if batch.is_empty() {
            return;
        }
        let _ = self.db.upsert_tracks(&batch);
        for t in batch {
            if self.db.get_audio_cache(&t.id).is_some()
                || self.in_flight_cache.contains(&t.id)
            {
                continue;
            }
            let me = Arc::clone(self);
            tokio::spawn(async move {
                me.prewarm_single_track(t.clone()).await;
                if !me.queue_cache.borrow().contains(&t.id) { return; }
                if let Some(entry) = me.prewarm.get(&t.id) {
                    if entry.is_complete || entry.supports_range {
                        let mut mapping = entry.mapping;
                        mapping.content_type = entry.content_type;
                        mapping.byte_len = entry.total_len as i64;
                        me.spawn_background_cache(t, mapping);
                    }
                }
            });
        }
    }

    async fn evict_if_needed(&self) {
        let (_, mut bytes) = self.db.audio_cache_stats();
        if bytes <= BUDGET_BYTES {
            return;
        }
        for row in self.db.list_audio_cache_lru() {
            if bytes <= BUDGET_BYTES {
                break;
            }
            let _ = fs::remove_file(self.cache_dir.join(&row.file_name)).await;
            self.db.delete_audio_cache(&row.track_id);
            bytes = (bytes - row.byte_len).max(0);
        }
    }

    async fn commit_cache_file(
        &self,
        track: &Track,
        part_path: &Path,
        file_name: &str,
        content_type: &str,
        byte_len: i64,
    ) -> Result<()> {
        let final_path = self.cache_dir.join(file_name);
        fs::rename(part_path, &final_path).await?;
        self.db.save_audio_cache(&AudioCacheEntry {
            track_id: track.id.clone(),
            file_name: file_name.to_string(),
            content_type: content_type.to_string(),
            byte_len,
            duration_sec: track.duration_sec,
            last_accessed_at: now_ms(),
            pinned: false,
        });
        self.evict_if_needed().await;
        Ok(())
    }

    /// Background full-track disk cacher using 2-way parallel `512 KB` sliding Range chunks
    /// for `googlevideo.com` (bypasses `zapret` `wssize` per-connection bandwidth cap).
    fn spawn_background_cache(self: &Arc<Self>, track: Track, mapping: SourceMapping) {
        if mapping.stream_url.is_empty()
            || mapping.provider == "soundcloud"
            || mapping.byte_len <= 0
            || mapping.byte_len as u64 > MAX_CACHE_FILE_BYTES
            || self.db.get_audio_cache(&track.id).is_some()
            || !self.in_flight_cache.insert(track.id.clone())
        {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let tid = track.id.clone();
            let ct = if mapping.content_type.is_empty() {
                "audio/mp4".to_string()
            } else {
                mapping.content_type.clone()
            };
            let file_name = cache_file_name_for(&tid, &ct);
            let part_path = me.cache_dir.join(format!("{file_name}.{}.part", now_ms()));
            let total_len = mapping.byte_len as u64;
            let mut queue = me.queue_cache.subscribe();
            let obsolete = async {
                loop {
                    if !queue.borrow_and_update().contains(&tid) { break; }
                    if queue.changed().await.is_err() { break; }
                }
            };
            let fill = async {
                let _permit = me.cache_sem.acquire().await?;
                fs::create_dir_all(&me.cache_dir).await?;
                let mut file = File::create(&part_path).await?;
                let mut written = 0u64;

                // Reuse RAM prewarm prefix if available to skip re-downloading 0..256 KiB
                if let Some(entry) = me.prewarm.get(&tid) {
                    if entry.mapping.stream_url == mapping.stream_url && entry.total_len == total_len
                        && !entry.prefix.is_empty() && entry.prefix.len() as u64 <= total_len {
                        file.write_all(&entry.prefix).await?;
                        written = entry.prefix.len() as u64;
                    }
                }

                let fb_url = build_youtube_fallback_url(&mapping.stream_url);
                let is_yt = Self::is_youtube_provider(&mapping.provider);
                let chunk_client = me.media_client_for(&mapping.provider).clone();

                if written < total_len {
                    let mut next_offset = written;
                    let mut in_flight: FuturesOrdered<_> = FuturesOrdered::new();

                    while next_offset < total_len && in_flight.len() < RANGE_WINDOW_CONCURRENCY {
                        let start = next_offset;
                        let end = (start + RANGE_CHUNK_BYTES - 1).min(total_len - 1);
                        next_offset = end + 1;
                        in_flight.push_back(fetch_range_chunk_owned(
                            chunk_client.clone(),
                            mapping.stream_url.clone(),
                            fb_url.clone(),
                            is_yt,
                            start,
                            end,
                            total_len,
                        ));
                    }

                    while let Some(chunk_res) = in_flight.next().await {
                        let chunk = chunk_res?;
                        written += chunk.len() as u64;
                        if written > MAX_CACHE_FILE_BYTES {
                            return Err(anyhow!("Cache file too large"));
                        }
                        file.write_all(&chunk).await?;
                        if next_offset < total_len {
                            let start = next_offset;
                            let end = (start + RANGE_CHUNK_BYTES - 1).min(total_len - 1);
                            next_offset = end + 1;
                            in_flight.push_back(fetch_range_chunk_owned(
                                chunk_client.clone(),
                                mapping.stream_url.clone(),
                                fb_url.clone(),
                                is_yt,
                                start,
                                end,
                                total_len,
                            ));
                        }
                    }
                }

                file.flush().await?;
                drop(file);
                if written == total_len && written > 0 {
                    me.commit_cache_file(&track, &part_path, &file_name, &ct, written as i64)
                        .await?;
                } else {
                    let _ = fs::remove_file(&part_path).await;
                }
                Ok(())
            };
            let res: Result<()> = tokio::select! {
                biased;
                _ = obsolete => Err(anyhow!("Queue changed")),
                result = fill => result,
            };
            if res.is_err() {
                let _ = fs::remove_file(&part_path).await;
            }
            me.in_flight_cache.remove(&tid);
        });
    }

    /// **InFlightStream Multiplexer**: Serves immediately from `PrewarmCache` RAM prefix (<5 ms)
    /// and seamlessly continues from byte offset `prefix.len()` (`256 KiB+`) via parallel `512 KB`
    /// sliding Range chunks, while teeing complete streams into disk cache.
    fn serve_from_prewarm(
        self: &Arc<Self>,
        method: &Method,
        req_headers: &HeaderMap,
        track: &Track,
        entry: &PrewarmEntry,
    ) -> Option<Response<Body>> {
        // SoundCloud HLS prewarmed stream
        if let Some(ref remaining_urls) = entry.hls_remaining {
            if *method == Method::HEAD {
                return Some(
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "audio/mp4")
                        .header(header::ACCEPT_RANGES, "none")
                        .body(Body::empty())
                        .unwrap(),
                );
            }
            let client = self.no_redirect_client.clone();
            let stream = async_stream_hls(
                client,
                entry.prefix.clone(),
                Bytes::new(),
                remaining_urls.clone(),
            );
            return Some(
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "audio/mp4")
                    .header(header::ACCEPT_RANGES, "none")
                    .body(Body::from_stream(stream))
                    .unwrap(),
            );
        }

        let total_len = entry.total_len;
        let prefix_len = entry.prefix.len() as u64;
        if total_len == 0 && !entry.is_complete {
            return None;
        }
        let effective_total = if total_len > 0 { total_len } else { prefix_len };

        let range = if let Some(rh) = req_headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
            match range_header(rh, effective_total) {
                Some(r) => Some(r),
                None => {
                    return Some(
                        Response::builder()
                            .status(StatusCode::RANGE_NOT_SATISFIABLE)
                            .header(header::CONTENT_RANGE, format!("bytes */{effective_total}"))
                            .body(Body::empty())
                            .unwrap(),
                    );
                }
            }
        } else {
            None
        };

        let (req_start, req_end, status) = match range {
            Some(r) => (r.start, r.end, StatusCode::PARTIAL_CONTENT),
            None => (0, effective_total.saturating_sub(1), StatusCode::OK),
        };
        let resp_len = req_end.saturating_sub(req_start) + 1;

        // If client seeks past the RAM prefix and upstream doesn't support Range, fall through
        if req_end >= prefix_len && !entry.supports_range {
            return None;
        }

        let ct = if entry.content_type.is_empty() {
            "audio/mp4"
        } else {
            &entry.content_type
        };

        let mut builder = Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, ct)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, resp_len.to_string());
        if range.is_some() {
            builder = builder.header(
                header::CONTENT_RANGE,
                format!("bytes {req_start}-{req_end}/{effective_total}"),
            );
        }
        if *method == Method::HEAD {
            return Some(builder.body(Body::empty()).unwrap());
        }

        // Fast path 1: Entire requested range fits inside RAM prefix -> 0 network requests (<1 ms!)
        if req_end < prefix_len {
            let slice = entry.prefix.slice((req_start as usize)..=(req_end as usize));
            return Some(builder.body(Body::from(slice)).unwrap());
        }

        // Fast path 2: Multiplexed InFlightStream: emit RAM prefix slice immediately + parallel
        // 512 KB sliding-window continuation from `prefix_len..=req_end`!
        let prefix_slice = if req_start < prefix_len {
            Some(entry.prefix.slice((req_start as usize)..(prefix_len as usize)))
        } else {
            None
        };
        let cont_start = req_start.max(prefix_len);
        // Only the consumer of a complete response owns the cache writer.
        let stream = build_sliding_range_stream(
            Arc::clone(self),
            track.clone(),
            entry.mapping.clone(),
            ct.to_string(),
            prefix_slice,
            cont_start,
            req_end,
            effective_total,
        );
        Some(builder.body(Body::from_stream(stream)).unwrap())
    }

    async fn serve_disk_cache(
        &self,
        method: &Method,
        req_headers: &HeaderMap,
        cached: &AudioCacheEntry,
    ) -> Option<Response<Body>> {
        let file_path = self.cache_dir.join(&cached.file_name);
        let meta = match fs::metadata(&file_path).await {
            Ok(m) => m,
            Err(_) => {
                self.db.delete_audio_cache(&cached.track_id);
                return None;
            }
        };
        self.db.touch_audio_cache(&cached.track_id);
        let size = meta.len();
        let range = if let Some(rh) = req_headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
            match range_header(rh, size) {
                Some(r) => Some(r),
                None => {
                    return Some(
                        Response::builder()
                            .status(StatusCode::RANGE_NOT_SATISFIABLE)
                            .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                            .body(Body::empty())
                            .unwrap(),
                    );
                }
            }
        } else {
            None
        };

        let ct = if cached.content_type.is_empty() {
            "audio/mp4"
        } else {
            &cached.content_type
        };
        let (status, len, start) = match range {
            Some(r) => (StatusCode::PARTIAL_CONTENT, r.end - r.start + 1, r.start),
            None => (StatusCode::OK, size, 0),
        };
        let mut builder = Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, ct)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, len.to_string());
        if let Some(r) = range {
            builder = builder.header(
                header::CONTENT_RANGE,
                format!("bytes {}-{}/{size}", r.start, r.end),
            );
        }
        if *method == Method::HEAD {
            return Some(builder.body(Body::empty()).unwrap());
        }
        let mut file = File::open(&file_path).await.ok()?;
        if start > 0 {
            file.seek(std::io::SeekFrom::Start(start)).await.ok()?;
        }
        let limited = file.take(len);
        let stream = ReaderStream::new(limited);
        Some(builder.body(Body::from_stream(stream)).unwrap())
    }

    /// Return disk cache file path for a track if it is fully cached on disk.
    pub fn cached_file_path(&self, track_id: &str) -> Option<PathBuf> {
        let cached = self.db.get_audio_cache(track_id)?;
        let p = self.cache_dir.join(&cached.file_name);
        if p.metadata().is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() as i64 == cached.byte_len) {
            self.db.touch_audio_cache(track_id);
            Some(p)
        } else {
            self.db.delete_audio_cache(track_id);
            None
        }
    }

    // Cache the listener's actual full response, including HLS and small files.
    // Forward chunks while writing. A broken or cancelled transfer never replaces a good file.
    fn cache_full_response(self: &Arc<Self>, track: &Track, response: Response<Body>) -> Response<Body> {
        let expected = response.headers().get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
        let complete_range = response.status() == StatusCode::PARTIAL_CONTENT && expected.is_some_and(|len|
            response.headers().get(header::CONTENT_RANGE).and_then(|v| v.to_str().ok())
                .is_some_and(|v| valid_content_range(v, 0, len.saturating_sub(1), len)));
        if (!complete_range && response.status() != StatusCode::OK) || expected.is_some_and(|n| n > MAX_CACHE_FILE_BYTES)
            || self.db.get_audio_cache(&track.id).is_some() || !self.in_flight_cache.insert(track.id.clone()) {
            return response;
        }
        let (parts, body) = response.into_parts();
        let ct = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
            .unwrap_or("audio/mp4").to_owned();
        let resolver = self.clone();
        let track = track.clone();
        let (tx, rx) = tokio::sync::mpsc::channel(6);
        tokio::spawn(async move {
            let name = cache_file_name_for(&track.id, &ct);
            let path = resolver.cache_dir.join(format!("{name}.{}.part", uuid::Uuid::new_v4()));
            let _ = fs::create_dir_all(&resolver.cache_dir).await;
            let mut file = File::create(&path).await.ok();
            let mut written = 0u64;
            let mut stream = body.into_data_stream();
            while let Some(item) = stream.next().await {
                let Ok(bytes) = item else {
                    file = None;
                    let _ = tx.send(item).await;
                    break;
                };
                written += bytes.len() as u64;
                if let Some(f) = &mut file {
                    if written > MAX_CACHE_FILE_BYTES || f.write_all(&bytes).await.is_err() { file = None; }
                }
                if tx.send(Ok(bytes)).await.is_err() { file = None; break; }
            }
            if let Some(mut f) = file {
                let ok = written > 0 && expected.is_none_or(|n| n == written) && f.flush().await.is_ok();
                drop(f);
                if ok {
                    let _ = resolver.commit_cache_file(&track, &path, &name, &ct, written as i64).await;
                }
            }
            let _ = fs::remove_file(path).await;
            resolver.in_flight_cache.remove(&track.id);
        });
        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        });
        Response::from_parts(parts, Body::from_stream(stream))
    }

    pub async fn stream_track(
        self: &Arc<Self>,
        method: &Method,
        req_headers: &HeaderMap,
        track: &Track,
        refresh: bool,
    ) -> Result<Response<Body>, (StatusCode, String)> {
        self.queue_cache.send_if_modified(|ids| ids.remove(&track.id));
        let response = self.open_stream(method, req_headers, track, refresh).await?;
        if *method == Method::GET {
            return Ok(self.cache_full_response(track, response));
        }
        Ok(response)
    }

    async fn open_stream(
        self: &Arc<Self>,
        method: &Method,
        req_headers: &HeaderMap,
        track: &Track,
        refresh: bool,
    ) -> Result<Response<Body>, (StatusCode, String)> {
        if refresh {
            self.prewarm.remove(&track.id);
        } else {
            // 0A) Disk cache hit -> instant local file stream
            if let Some(cached) = self.db.get_audio_cache(&track.id) {
                if let Some(resp) = self.serve_disk_cache(method, req_headers, &cached).await {
                    return Ok(resp);
                }
            }
            // 0B) RAM PrewarmCache hit -> <5 ms start from RAM + seamless sliding-window continuation!
            if let Some(entry) = self.prewarm.get(&track.id) {
                if let Some(resp) = self.serve_from_prewarm(method, req_headers, track, &entry) {
                    return Ok(resp);
                }
            }
            // 0C) If a background pre-warm for this exact track is already in flight, wait up to
            // 350 ms for it to populate RAM so we don't fire a duplicate network request.
            if let Some(notify_ref) = self.in_flight_prewarm.get(&track.id).map(|r| r.clone()) {
                let _ = tokio::time::timeout(
                    Duration::from_millis(350),
                    notify_ref.notified(),
                )
                .await;
                if let Some(entry) = self.prewarm.get(&track.id) {
                    if let Some(resp) = self.serve_from_prewarm(method, req_headers, track, &entry)
                    {
                        return Ok(resp);
                    }
                }
            }
        }

        let range_hdr = req_headers.get(header::RANGE).and_then(|v| v.to_str().ok());
        let existing = self.db.get_mapping(&track.id);
        let allow_race = Self::is_catalog_source(&track.source)
            && !existing.as_ref().map(|e| e.pinned).unwrap_or(false);

        let mut winner: Option<RaceWinner> = None;

        // 1) Try existing non-expired mapping (with strict first-byte timeout & primary+mn[1] race)
        if !refresh {
            if let Some(ex) = existing
                .as_ref()
                .filter(|e| !e.stream_url.is_empty() && e.expires_at > now_sec() + 30)
            {
                if ex.provider == "soundcloud" {
                    winner = self
                        .load_soundcloud_verified(
                            ex,
                            method,
                            range_hdr,
                            FIRST_AUDIO_BYTE_TIMEOUT_MS,
                        )
                        .await
                        .ok();
                } else if let Ok(upstream) = self
                    .fetch_yt_verified_race_with(
                        self.media_client_for(&ex.provider),
                        &ex.stream_url,
                        method,
                        range_hdr,
                        FIRST_AUDIO_BYTE_TIMEOUT_MS,
                        None,
                    )
                    .await
                {
                    let mut m = ex.clone();
                    if upstream.url != m.stream_url {
                        m.stream_url = upstream.url.clone();
                        m = self.db.save_mapping(&m);
                    }
                    winner = Some(RaceWinner::Direct {
                        mapping: m,
                        upstream,
                    });
                }
            }
        }

        // 2) Cold / refreshed / failed-existing path -> All-At-Once Race!
        if winner.is_none() {
            if allow_race {
                winner = Some(self.race_all_sources(track, method, range_hdr).await?);
            } else {
                let m = self
                    .resolve_track(track, true)
                    .await
                    .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
                if m.provider == "soundcloud" {
                    winner = Some(
                        self.load_soundcloud_verified(&m, method, range_hdr, 1800)
                            .await
                            .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?,
                    );
                } else {
                    let upstream = self
                        .fetch_yt_verified_race_with(
                            self.media_client_for(&m.provider),
                            &m.stream_url,
                            method,
                            range_hdr,
                            1800,
                            None,
                        )
                        .await
                        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
                    winner = Some(RaceWinner::Direct {
                        mapping: m,
                        upstream,
                    });
                }
            }
        }

        let win = winner.unwrap();
        match win {
            RaceWinner::SegmentedHls {
                init,
                first,
                remaining_urls,
                ..
            } => {
                if *method == Method::HEAD {
                    return Ok(Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "audio/mp4")
                        .header(header::ACCEPT_RANGES, "none")
                        .body(Body::empty())
                        .unwrap());
                }
                let client = self.no_redirect_client.clone();
                let stream = async_stream_hls(client, init, first, remaining_urls);
                Ok(Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "audio/mp4")
                    .header(header::ACCEPT_RANGES, "none")
                    .body(Body::from_stream(stream))
                    .unwrap())
            }
            RaceWinner::Direct { mapping, upstream } => {
                let up_status = upstream.status;
                if up_status.as_u16() == 416 {
                    let mut b = Response::builder().status(StatusCode::RANGE_NOT_SATISFIABLE);
                    if let Some(ref cr) = upstream.content_range {
                        if let Ok(v) = HeaderValue::from_str(cr) {
                            b = b.header(header::CONTENT_RANGE, v);
                        }
                    }
                    return Ok(b.body(Body::empty()).unwrap());
                }

                let content_type = if !upstream.content_type.is_empty() {
                    upstream.content_type.clone()
                } else if !mapping.content_type.is_empty() {
                    mapping.content_type.clone()
                } else {
                    "audio/mp4".to_string()
                };
                let total_len = upstream
                    .content_range
                    .as_deref()
                    .map(parse_total_from_content_range)
                    .filter(|&n| n > 0)
                    .or(upstream.content_length)
                    .unwrap_or(mapping.byte_len.max(0) as u64);

                if up_status == StatusCode::PARTIAL_CONTENT {
                    let bounds = range_hdr.and_then(|rh| range_header(rh, total_len));
                    let (start, end) = bounds.map(|r| (r.start, r.end))
                        .unwrap_or((0, total_len.saturating_sub(1)));
                    if !upstream.content_range.as_deref().is_some_and(|cr| valid_content_range(cr, start, end, total_len))
                        || upstream.content_length.is_some_and(|len| len != end - start + 1) {
                        return Err((StatusCode::BAD_GATEWAY, "STREAM_INTERRUPTED: invalid range".into()));
                    }
                }
                let resp_status = if range_hdr.is_some() && up_status.as_u16() == 206 {
                    StatusCode::PARTIAL_CONTENT
                } else {
                    StatusCode::OK
                };
                let mut builder = Response::builder()
                    .status(resp_status)
                    .header(header::CONTENT_TYPE, &content_type)
                    .header(header::ACCEPT_RANGES, "bytes");
                if let Some(cl) = upstream.content_length {
                    builder = builder.header(header::CONTENT_LENGTH, cl.to_string());
                }
                if range_hdr.is_some() {
                    if let Some(ref cr) = upstream.content_range {
                        builder = builder.header(header::CONTENT_RANGE, cr);
                    }
                }
                if *method == Method::HEAD {
                    return Ok(builder.body(Body::empty()).unwrap());
                }

                // Yield the already-verified first chunk immediately, followed by remaining chunks
                // (or switch to parallel sliding Range chunks for large googlevideo streams starting at 0!)
                let first_chunk = upstream.first_chunk;
                let rest = upstream.rest;

                // If this is a googlevideo stream starting from byte 0 with a large total size,
                // seamlessly hand off after the first verified chunk to parallel 512 KB sliding chunks
                // so `zapret` `wssize` throttling cannot starve playback!
                let starts_at_zero = range_hdr.is_none()
                    || range_hdr
                        .map(|r| r.trim().starts_with("bytes=0-"))
                        .unwrap_or(false);
                let requested_end = range_hdr
                    .and_then(|rh| range_header(rh, total_len))
                    .map(|r| r.end)
                    .unwrap_or_else(|| total_len.saturating_sub(1));

                if starts_at_zero
                    && is_googlevideo_url(&upstream.url)
                    && total_len > RANGE_CHUNK_BYTES
                    && (first_chunk.len() as u64) < requested_end + 1
                {
                    let cont_start = first_chunk.len() as u64;
                    let mut m_win = mapping.clone();
                    m_win.stream_url = upstream.url;
                    let stream = build_sliding_range_stream(
                        Arc::clone(self),
                        track.clone(),
                        m_win,
                        content_type,
                        Some(first_chunk),
                        cont_start,
                        requested_end,
                        total_len,
                    );
                    return Ok(builder.body(Body::from_stream(stream)).unwrap());
                }

                let combined = prepend_first_chunk(first_chunk, rest);
                Ok(builder.body(Body::from_stream(combined)).unwrap())
            }
        }
    }

    pub async fn clear_cache(&self) -> (bool, usize) {
        self.slow_hosts.clear();
        self.prewarm.clear();
        let rows = self.db.list_audio_cache_lru();
        let mut cleared = 0;
        for row in rows {
            let _ = fs::remove_file(self.cache_dir.join(&row.file_name)).await;
            self.db.delete_audio_cache(&row.track_id);
            cleared += 1;
        }
        (true, cleared)
    }

    pub fn cache_stats(&self) -> Value {
        let (count, bytes) = self.db.audio_cache_stats();
        let (prewarm_count, prewarm_bytes) = self.prewarm.stats();
        json!({
            "count": count,
            "bytes": bytes,
            "budgetBytes": BUDGET_BYTES,
            "prewarmCount": prewarm_count,
            "prewarmBytes": prewarm_bytes,
        })
    }
}

struct InFlightCleanup {
    map: Arc<DashMap<String, Arc<Notify>>>,
    key: String,
    notify: Arc<Notify>,
}

impl Drop for InFlightCleanup {
    fn drop(&mut self) {
        self.map.remove(&self.key);
        self.notify.notify_waiters();
    }
}

fn scopeguard_cleanup(
    map: Arc<DashMap<String, Arc<Notify>>>,
    key: String,
    notify: Arc<Notify>,
) -> InFlightCleanup {
    InFlightCleanup { map, key, notify }
}

fn prepend_first_chunk(
    first: Bytes,
    rest: Option<BoxStream<'static, std::result::Result<Bytes, reqwest::Error>>>,
) -> impl futures_util::Stream<Item = std::result::Result<Bytes, std::io::Error>> {
    let first_stream = futures_util::stream::once(async move { Ok::<Bytes, std::io::Error>(first) });
    let tail = match rest {
        Some(s) => s
            .map(|r| r.map_err(std::io::Error::other))
            .boxed(),
        None => futures_util::stream::empty().boxed(),
    };
    first_stream.chain(tail)
}

#[allow(clippy::too_many_arguments)]
fn build_sliding_range_stream(
    resolver: Arc<AudioResolver>,
    _track: Track,
    mapping: SourceMapping,
    _content_type: String,
    initial_prefix: Option<Bytes>,
    cont_start: u64,
    req_end: u64,
    total_len: u64,
) -> impl futures_util::Stream<Item = std::result::Result<Bytes, std::io::Error>> {
    let (tx, rx) = tokio::sync::mpsc::channel(6);
    tokio::spawn(async move {
        if let Some(pref) = initial_prefix {
            if tx.send(Ok(pref)).await.is_err() { return; }
        }

        // 2) Parallel sliding-window Range chunks (2 concurrent × 512 KB)
        let fb_url = build_youtube_fallback_url(&mapping.stream_url);
        let is_yt = AudioResolver::is_youtube_provider(&mapping.provider);
        let chunk_client = resolver.media_client_for(&mapping.provider).clone();
        let mut next_offset = cont_start;
        let mut in_flight: FuturesOrdered<_> = FuturesOrdered::new();

        while next_offset <= req_end && in_flight.len() < RANGE_WINDOW_CONCURRENCY {
            let start = next_offset;
            let end = (start + RANGE_CHUNK_BYTES - 1).min(req_end);
            next_offset = end + 1;
            in_flight.push_back(fetch_range_chunk_owned(
                chunk_client.clone(),
                mapping.stream_url.clone(),
                fb_url.clone(),
                is_yt,
                start,
                end,
                total_len,
            ));
        }

        while let Some(chunk_res) = in_flight.next().await {
            match chunk_res {
                Ok(chunk) => {
                    if tx.send(Ok(chunk)).await.is_err() { return; }
                    if next_offset <= req_end {
                        let start = next_offset;
                        let end = (start + RANGE_CHUNK_BYTES - 1).min(req_end);
                        next_offset = end + 1;
                        in_flight.push_back(fetch_range_chunk_owned(
                            chunk_client.clone(),
                            mapping.stream_url.clone(),
                            fb_url.clone(),
                            is_yt,
                            start,
                            end,
                            total_len,
                        ));
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                    return;
                }
            }
        }

    });

    futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    })
}

fn async_stream_hls(
    client: Client,
    init: bytes::Bytes,
    first: bytes::Bytes,
    remaining: Vec<String>,
) -> impl futures_util::Stream<Item = std::result::Result<bytes::Bytes, std::io::Error>> {
    let (tx, rx) =
        tokio::sync::mpsc::channel::<std::result::Result<bytes::Bytes, std::io::Error>>(8);
    tokio::spawn(async move {
        if !init.is_empty() && tx.send(Ok(init)).await.is_err() {
            return;
        }
        if !first.is_empty() && tx.send(Ok(first)).await.is_err() {
            return;
        }
        for batch in remaining.chunks(5) {
            let futs: Vec<_> = batch
                .iter()
                .map(|url| fetch_hls_segment(&client, url, 4 * 1024 * 1024))
                .collect();
            for res in futures_util::future::join_all(futs).await {
                match res {
                    Ok(seg) => {
                        if tx.send(Ok(seg)).await.is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                        return;
                    }
                }
            }
        }
    });
    futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn interrupted_range_resumes_at_first_missing_byte() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for (offset, payload) in [(2, "cd"), (4, "efgh")] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = vec![0; 4096];
                let n = socket.read(&mut request).await.unwrap();
                assert!(String::from_utf8_lossy(&request[..n]).to_lowercase()
                    .contains(&format!("range: bytes={offset}-7")));
                let reply = format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {offset}-7/8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}", 8-offset);
                socket.write_all(reply.as_bytes()).await.unwrap();
                socket.shutdown().await.unwrap();
            }
        });
        let client = Client::builder().no_proxy().build().unwrap();
        let body = fetch_range_chunk_bytes(&client, &url, None, false, 2, 7, 8).await.unwrap();
        assert_eq!(&body[..], b"cdefgh");
        server.await.unwrap();
        assert!(!valid_content_range("bytes 2-7/9", 2, 7, 8));
        assert!(!valid_content_range("bytes 1-7/8", 2, 7, 8));
    }

    #[test]
    fn test_candidate_scoring_and_fallback_url() {
        let t = Track {
            id: "dz:1".into(),
            title: "Группа крови".into(),
            artist: "Кино".into(),
            duration_sec: 285.0,
            ..Default::default()
        };
        let good = score_candidate("Группа крови", "Кино - Topic", 285.0, &t);
        let bad = score_candidate("Группа крови (Live Cover)", "Someone", 285.0, &t);
        assert!(good > 100);
        assert!(bad < good);

        let url = "https://rr3---sn-abc.googlevideo.com/videoplayback?mn=sn-abc,sn-def&fvip=3";
        let fb = build_youtube_fallback_url(url).unwrap();
        assert!(fb.contains("rr3---sn-def.googlevideo.com"));
        assert!(fb.contains("fallback_count=1"));
    }

    #[test]
    fn test_is_catalog_source_accepts_yandex_itunes_deezer() {
        assert!(AudioResolver::is_catalog_source("deezer"));
        assert!(AudioResolver::is_catalog_source("yandex"));
        assert!(AudioResolver::is_catalog_source("itunes"));
        assert!(!AudioResolver::is_catalog_source("local"));
        assert!(!AudioResolver::is_catalog_source("youtube"));
        assert!(!AudioResolver::is_catalog_source("soundcloud"));
    }

    #[test]
    fn test_is_youtube_provider_accepts_direct_fallback() {
        assert!(AudioResolver::is_youtube_provider("youtube"));
        assert!(AudioResolver::is_youtube_provider("youtube-direct"));
        assert!(!AudioResolver::is_youtube_provider("soundcloud"));
        assert!(!AudioResolver::is_youtube_provider("deezer"));
    }

    #[test]
    fn test_bound_yt_range_and_ua_selection() {
        let vis_url = "https://rr5---sn-abc.googlevideo.com/videoplayback?c=VISIONOS&clen=3143557";
        let ios_url = "https://rr5---sn-abc.googlevideo.com/videoplayback?c=IOS&clen=1185749";
        assert_eq!(yt_ua_for_url(vis_url), VISIONOS_USER_AGENT);
        assert_eq!(yt_ua_for_url(ios_url), IOS_USER_AGENT);
        assert_eq!(
            bound_yt_range(vis_url, None, 0).as_deref(),
            Some("bytes=0-3143556")
        );
        assert_eq!(
            bound_yt_range(vis_url, Some("bytes=0-"), 0).as_deref(),
            Some("bytes=0-3143556")
        );
        assert_eq!(
            bound_yt_range(vis_url, Some("bytes=100-"), 0).as_deref(),
            Some("bytes=100-3143556")
        );
        assert_eq!(
            bound_yt_range(vis_url, Some("bytes=0-65535"), 0).as_deref(),
            Some("bytes=0-65535")
        );
    }

    #[test]
    fn test_version_guard_rejects_ru_cover_slowed_live_but_allows_matching_variant() {
        let orig = Track {
            id: "ym:101".into(),
            title: "Группа крови".into(),
            artist: "Кино".into(),
            duration_sec: 285.0,
            ..Default::default()
        };
        assert!(is_acceptable_candidate(
            "Группа крови",
            "Кино - Topic",
            285.0,
            None,
            &orig
        ));
        assert!(!is_acceptable_candidate(
            "Группа крови (кавер под гитару)",
            "Кино",
            285.0,
            None,
            &orig
        ));
        assert!(!is_acceptable_candidate(
            "Группа крови (замедленная версия)",
            "Кино",
            290.0,
            None,
            &orig
        ));
        assert!(!is_acceptable_candidate(
            "Группа крови (лайв концерт)",
            "Кино",
            285.0,
            None,
            &orig
        ));

        let slowed = Track {
            id: "yt:abc12345678".into(),
            title: "Группа крови (Slowed)".into(),
            artist: "Кино".into(),
            duration_sec: 320.0,
            ..Default::default()
        };
        assert!(is_acceptable_candidate(
            "Группа крови (Slowed + Reverb)",
            "Кино",
            320.0,
            None,
            &slowed
        ));
    }
}
