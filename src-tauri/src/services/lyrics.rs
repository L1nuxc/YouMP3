use crate::db::MusicDb;
use crate::models::{GeniusCacheEntry, LyricsEntry, Track};
use crate::utils::now_ms;
use anyhow::{anyhow, Result};
use once_cell::sync::Lazy;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;

const LRCLIB_BASE: &str = "https://lrclib.net/api";
const GENIUS_API_BASE: &str = "https://api.genius.com";
const GENIUS_WEB_API_BASE: &str = "https://genius.com/api";
const USER_AGENT: &str = "YouMP3/1.0.5 (local desktop music player)";
const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const NOT_FOUND_TTL_MS: i64 = 24 * 60 * 60 * 1000;
const GENIUS_FOUND_TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;

static TAG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"<[^>]+>").unwrap());
static REF_LINK_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<a[^>]*href=["'](?:/|https://genius\.com/)(\d+)/[^"']*["'][^>]*>(.*?)</a>"#)
        .unwrap()
});
static LYRICS_CONTAINER_OPEN_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<div\b[^>]*data-lyrics-container\s*=\s*["']true["'][^>]*>"#).unwrap()
});
static DIV_TOKEN_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<\s*/?\s*div\b[^>]*>"#).unwrap()
});
static EXCLUDED_DIV_OPEN_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<div\b[^>]*(?:data-exclude-from-selection\s*=\s*["']true["']|class\s*=\s*["'][^"']*LyricsHeader[^"']*["'])[^>]*>"#).unwrap()
});
static STRIP_NON_TEXT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<(?:script|style|svg|noscript)\b[^>]*>.*?</(?:script|style|svg|noscript)>"#).unwrap()
});
static BLOCK_CLOSE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?i)</(?:div|p)>"#).unwrap()
});
static BR_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)<br\s*/?>").unwrap());
static HEADER_LINE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\[[^\]]+\]$").unwrap());
static JUNK_LINE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(?:\d+\s+Contributors?.*|Translations?.*|See\s+.*\s+Live.*|Get tickets.*|You might also like.*|\d*Embed)$").unwrap()
});
static CLEAN_TITLE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\s*(?:\(|\[)(?:feat\.?|ft\.?|prod\.?|with|official|video|audio|lyrics|visualizer|slowed|sped up|remix|explicit|clean|deluxe|remaster(?:ed)?|version)[^)\]]*(?:\)|\])").unwrap()
});

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeniusLine {
    pub text: String,
    #[serde(default)]
    pub is_header: bool,
    #[serde(default)]
    pub referent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeniusAnnotation {
    pub fragment: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_html: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub votes: i64,
}

fn escape_html_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn safe_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let full = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else if trimmed.starts_with('/') {
        format!("https://genius.com{trimmed}")
    } else {
        trimmed.to_string()
    };
    let parsed = url::Url::parse(&full).ok()?;
    if matches!(parsed.scheme(), "https" | "http") {
        Some(parsed.to_string())
    } else {
        None
    }
}

/// Convert Genius API `dom` JSON node into sanitized rich HTML and collect image URLs.
pub fn genius_dom_to_safe_html(node: &Value) -> (String, Vec<String>) {
    let mut html = String::new();
    let mut images = Vec::new();
    render_genius_dom_node(node, &mut html, &mut images, 0);
    (html.trim().to_string(), images)
}

fn render_genius_dom_node(node: &Value, out: &mut String, images: &mut Vec<String>, depth: usize) {
    if depth > 24 {
        return;
    }
    if let Some(s) = node.as_str() {
        out.push_str(&escape_html_text(s));
        return;
    }
    let Some(obj) = node.as_object() else {
        return;
    };
    let tag = obj
        .get("tag")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let attrs = obj.get("attributes").and_then(|v| v.as_object());
    let children = obj.get("children").and_then(|v| v.as_array());

    match tag.as_str() {
        "" | "root" | "div" | "span" => {
            if let Some(ch) = children {
                for c in ch {
                    render_genius_dom_node(c, out, images, depth + 1);
                }
            }
        }
        "br" => out.push_str("<br />"),
        "img" => {
            let src = attrs
                .and_then(|a| a.get("src").or_else(|| a.get("data-src")))
                .and_then(|v| v.as_str())
                .and_then(safe_http_url);
            if let Some(url) = src {
                let alt = attrs
                    .and_then(|a| a.get("alt"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !images.contains(&url) && images.len() < 12 {
                    images.push(url.clone());
                }
                out.push_str(&format!(
                    r#"<figure class="genius-ann-media"><img src="{}" alt="{}" loading="lazy" decoding="async" referrerpolicy="no-referrer" /></figure>"#,
                    escape_html_text(&url),
                    escape_html_text(alt)
                ));
            }
        }
        "a" => {
            let href = attrs
                .and_then(|a| a.get("href"))
                .and_then(|v| v.as_str())
                .and_then(safe_http_url);
            let mut inner = String::new();
            if let Some(ch) = children {
                for c in ch {
                    render_genius_dom_node(c, &mut inner, images, depth + 1);
                }
            }
            if let Some(url) = href {
                if inner.trim().is_empty() {
                    inner = escape_html_text(&url);
                }
                out.push_str(&format!(
                    r#"<a class="genius-ann-link" href="{0}" data-action="open-genius-url" data-url="{0}" rel="noopener noreferrer">{1}</a>"#,
                    escape_html_text(&url),
                    inner
                ));
            } else {
                out.push_str(&inner);
            }
        }
        "iframe" => {
            let src = attrs
                .and_then(|a| a.get("src"))
                .and_then(|v| v.as_str())
                .and_then(safe_http_url);
            if let Some(url) = src {
                let label = if url.contains("youtube") || url.contains("youtu.be") {
                    "Смотреть видео на YouTube"
                } else if url.contains("soundcloud") {
                    "Слушать на SoundCloud"
                } else if url.contains("spotify") {
                    "Открыть в Spotify"
                } else {
                    "Открыть встроенный материал"
                };
                out.push_str(&format!(
                    r#"<p><a class="genius-ann-embed-link" href="{0}" data-action="open-genius-url" data-url="{0}" rel="noopener noreferrer">{1} ↗</a></p>"#,
                    escape_html_text(&url),
                    label
                ));
            }
        }
        "p" | "blockquote" | "strong" | "b" | "em" | "i" | "ul" | "ol" | "li" => {
            let mut inner = String::new();
            if let Some(ch) = children {
                for c in ch {
                    render_genius_dom_node(c, &mut inner, images, depth + 1);
                }
            }
            if !inner.trim().is_empty() {
                out.push('<');
                out.push_str(&tag);
                out.push('>');
                out.push_str(&inner);
                out.push_str("</");
                out.push_str(&tag);
                out.push('>');
            }
        }
        _ => {
            if let Some(ch) = children {
                for c in ch {
                    render_genius_dom_node(c, out, images, depth + 1);
                }
            }
        }
    }
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&#x200b;", "")
        .replace('\u{200b}', "")
}

fn strip_tags(s: &str) -> String {
    decode_html_entities(&TAG_RE.replace_all(s, ""))
}

/// Extract balanced `<div>...</div>` inner slice starting right after the opening `<div ...>` tag.
fn find_balanced_div_end(html: &str, content_start: usize) -> usize {
    let mut depth: i32 = 1;
    for m in DIV_TOKEN_RE.find_iter(&html[content_start..]) {
        let tok = m.as_str();
        let is_close = tok.as_bytes().get(1).is_some_and(|&b| b == b'/')
            || tok[1..].trim_start().starts_with('/');
        let is_self_closing = tok.ends_with("/>");
        if is_close {
            depth -= 1;
            if depth == 0 {
                return content_start + m.start();
            }
        } else if !is_self_closing {
            depth += 1;
        }
    }
    html.len()
}

/// Remove excluded nested `<div>` blocks (e.g., `data-exclude-from-selection="true"`, `LyricsHeader`)
/// using balanced tag depth tracking so inner lyrics after headers are preserved completely.
fn strip_excluded_divs(input: &str) -> String {
    let mut current = STRIP_NON_TEXT_RE.replace_all(input, "").into_owned();
    for _ in 0..32 {
        let Some(m) = EXCLUDED_DIV_OPEN_RE.find(&current) else {
            break;
        };
        let inner_end = find_balanced_div_end(&current, m.end());
        let close_end = if inner_end < current.len() {
            current[inner_end..]
                .find('>')
                .map(|off| inner_end + off + 1)
                .unwrap_or(current.len())
        } else {
            current.len()
        };
        let mut next = String::with_capacity(current.len());
        next.push_str(&current[..m.start()]);
        next.push_str(&current[close_end..]);
        current = next;
    }
    current
}

/// Extract all balanced `<div data-lyrics-container="true">...</div>` blocks from Genius HTML.
fn extract_lyrics_containers(html: &str) -> Vec<String> {
    let mut containers = Vec::new();
    let mut search_from = 0usize;
    while search_from < html.len() {
        let Some(m) = LYRICS_CONTAINER_OPEN_RE.find(&html[search_from..]) else {
            break;
        };
        let content_start = search_from + m.end();
        let content_end = find_balanced_div_end(html, content_start);
        containers.push(html[content_start..content_end].to_string());
        search_from = content_end.saturating_add(6).min(html.len());
    }
    containers
}

/// Parse Genius HTML containing `data-lyrics-container="true"` into structured lines with `referent_id`.
pub fn parse_genius_lyrics_html(html: &str) -> Vec<GeniusLine> {
    let mut containers = extract_lyrics_containers(html);
    if containers.is_empty() && !html.contains("<html") && !html.trim().is_empty() {
        containers.push(html.to_string());
    }
    let mut lines: Vec<GeniusLine> = Vec::new();
    for raw_block in containers {
        let block = strip_excluded_divs(&raw_block);
        // Replace <a href="/12345/...">...</a> with line-tagged markers preserving referent_id
        let mut cursor = 0usize;
        let mut segments: Vec<(Option<String>, String)> = Vec::new();
        for caps in REF_LINK_RE.captures_iter(&block) {
            let full = caps.get(0).unwrap();
            if full.start() > cursor {
                segments.push((None, block[cursor..full.start()].to_string()));
            }
            let rid = caps.get(1).map(|m| m.as_str().to_string());
            let inner = caps.get(2).map(|m| m.as_str().to_string()).unwrap_or_default();
            segments.push((rid, inner));
            cursor = full.end();
        }
        if cursor < block.len() {
            segments.push((None, block[cursor..].to_string()));
        }

        let mut cur_text = String::new();
        let mut cur_ref: Option<String> = None;
        let flush = |out: &mut Vec<GeniusLine>, text: &mut String, rid: &mut Option<String>| {
            let trimmed = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !trimmed.is_empty() && !JUNK_LINE_RE.is_match(&trimmed) {
                let is_header = HEADER_LINE_RE.is_match(&trimmed);
                out.push(GeniusLine {
                    text: trimmed,
                    is_header,
                    referent_id: if is_header { None } else { rid.take() },
                });
            }
            text.clear();
            *rid = None;
        };

        for (rid, raw_chunk) in segments {
            let with_br = BR_RE.replace_all(&raw_chunk, "\n");
            let with_nl = BLOCK_CLOSE_RE.replace_all(&with_br, "\n");
            let clean = strip_tags(&with_nl);
            let parts: Vec<&str> = clean.split('\n').collect();
            for (idx, part) in parts.iter().enumerate() {
                if idx > 0 {
                    flush(&mut lines, &mut cur_text, &mut cur_ref);
                }
                if !part.is_empty() {
                    cur_text.push_str(part);
                    if cur_ref.is_none() && rid.is_some() && !part.trim().is_empty() {
                        cur_ref = rid.clone();
                    }
                }
            }
        }
        if !cur_text.trim().is_empty() {
            flush(&mut lines, &mut cur_text, &mut cur_ref);
        }
    }
    // Trim excessive leading/trailing blank lines
    while lines.first().is_some_and(|l| l.text.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.text.is_empty()) {
        lines.pop();
    }
    lines
}

/// Attach referent annotations onto plain lyrics lines when lyrics HTML was unavailable (fallback).
pub fn attach_referents_to_plain(
    plain: &str,
    annotations: &HashMap<String, GeniusAnnotation>,
) -> Vec<GeniusLine> {
    let mut out = Vec::new();
    for raw in plain.lines() {
        let text = raw.trim().to_string();
        let is_header = HEADER_LINE_RE.is_match(&text);
        let lower = text.to_lowercase();
        let referent_id = if is_header || lower.len() < 4 {
            None
        } else {
            annotations.iter().find_map(|(rid, ann)| {
                let frag = ann.fragment.to_lowercase();
                if !frag.is_empty() && (frag.contains(&lower) || lower.contains(&frag)) {
                    Some(rid.clone())
                } else {
                    None
                }
            })
        };
        out.push(GeniusLine {
            text,
            is_header,
            referent_id,
        });
    }
    out
}

fn genius_entry_to_json(entry: &GeniusCacheEntry) -> Value {
    let lines: Value = serde_json::from_str(&entry.lines_json).unwrap_or_else(|_| json!([]));
    let annotations: Value =
        serde_json::from_str(&entry.annotations_json).unwrap_or_else(|_| json!({}));
    json!({
        "track_id": entry.track_id,
        "song_id": entry.song_id,
        "title": entry.title,
        "artist": entry.artist,
        "url": entry.url,
        "about": entry.about,
        "lines": lines,
        "annotations": annotations,
        "status": entry.status,
        "source": entry.source,
    })
}

fn norm_simple(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn pick_genius_hit<'a>(hits: &'a [Value], track: &Track) -> Option<&'a Value> {
    let want_title = norm_simple(&track.title);
    let want_artist = norm_simple(&track.artist);
    let mut best: Option<(i32, &Value)> = None;
    for h in hits {
        let res = h.get("result").unwrap_or(h);
        let title = res.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let artist = res
            .pointer("/primary_artist/name")
            .or_else(|| res.get("artist_names"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let url = res.get("url").and_then(|v| v.as_str()).unwrap_or("");
        if title.is_empty() || url.is_empty() {
            continue;
        }
        let gt = norm_simple(title);
        let ga = norm_simple(artist);
        let mut score = 0;
        if gt == want_title {
            score += 60;
        } else if !want_title.is_empty() && (gt.contains(&want_title) || want_title.contains(&gt)) {
            score += 35;
        }
        if !want_artist.is_empty() {
            if ga == want_artist {
                score += 45;
            } else if ga.contains(&want_artist) || want_artist.contains(&ga) {
                score += 25;
            }
        }
        if title.to_lowercase().contains("translation")
            || title.to_lowercase().contains("перевод")
            || title.to_lowercase().contains("romanized")
        {
            score -= 50;
        }
        if score >= 30 && best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
            best = Some((score, res));
        }
    }
    best.map(|(_, v)| v)
}

fn parse_referents_json(val: &Value) -> HashMap<String, GeniusAnnotation> {
    let mut map = HashMap::new();
    let Some(arr) = val
        .pointer("/response/referents")
        .and_then(|v| v.as_array())
    else {
        return map;
    };
    for item in arr {
        let Some(id_num) = item.get("id").and_then(|v| v.as_i64()) else {
            continue;
        };
        let fragment = item
            .get("fragment")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let Some(ann) = item
            .get("annotations")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
        else {
            continue;
        };
        let body = ann
            .pointer("/body/plain")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let (body_html, images) = ann
            .pointer("/body/dom")
            .map(genius_dom_to_safe_html)
            .unwrap_or_default();
        if body.is_empty() && body_html.is_empty() && images.is_empty() {
            continue;
        }
        let verified = ann
            .get("verified")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let votes = ann
            .get("votes_total")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        map.insert(
            id_num.to_string(),
            GeniusAnnotation {
                fragment,
                body,
                body_html,
                images,
                verified,
                votes,
            },
        );
    }
    map
}

fn build_genius_queries(track: &Track) -> Vec<String> {
    let raw_title = track.title.trim();
    let raw_artist = track.artist.trim();
    let clean_title = CLEAN_TITLE_RE.replace_all(raw_title, "").trim().to_string();
    let primary_artist = raw_artist
        .split(|c| matches!(c, ',' | '&' | ';'))
        .next()
        .unwrap_or(raw_artist)
        .trim();

    let mut out = Vec::new();
    let mut push_unique = |q: String| {
        let trimmed = q.split_whitespace().collect::<Vec<_>>().join(" ");
        if !trimmed.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&trimmed)) {
            out.push(trimmed);
        }
    };
    push_unique(format!("{raw_artist} {raw_title}"));
    push_unique(format!("{primary_artist} {clean_title}"));
    if !clean_title.is_empty() {
        push_unique(clean_title);
    }
    out
}

fn cache_looks_truncated_or_legacy(entry: &GeniusCacheEntry) -> bool {
    if entry.status != "found" {
        return false;
    }
    if let Ok(lines) = serde_json::from_str::<Vec<GeniusLine>>(&entry.lines_json) {
        if lines
            .first()
            .is_some_and(|l| JUNK_LINE_RE.is_match(l.text.trim()))
        {
            return true;
        }
    }
    false
}

pub async fn get_genius(
    client: &Client,
    db: &MusicDb,
    track: &Track,
    api_token: Option<&str>,
    force: bool,
) -> Result<Value> {
    if track.id.is_empty() {
        return Err(anyhow!("Track id is required"));
    }
    let now = now_ms();
    if !force {
        if let Some(cached) = db.get_genius_cache(&track.id) {
            let ttl = if cached.status == "found" {
                GENIUS_FOUND_TTL_MS
            } else {
                NOT_FOUND_TTL_MS
            };
            if now - cached.updated_at < ttl
                && cached.status != "needs_webview"
                && !cache_looks_truncated_or_legacy(&cached)
            {
                return Ok(genius_entry_to_json(&cached));
            }
        }
    }

    let queries = build_genius_queries(track);
    let Some(query) = queries.first().cloned() else {
        return Ok(json!({
            "track_id": track.id,
            "status": "not_found",
            "lines": [],
            "annotations": {},
            "about": "",
            "source": "genius"
        }));
    };

    let token = api_token
        .map(str::trim)
        .map(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
                .unwrap_or(s)
                .trim()
        })
        .filter(|s| !s.is_empty());
    let mut song_id: i64 = 0;
    let mut song_title = track.title.clone();
    let mut song_artist = track.artist.clone();
    let mut song_url = String::new();
    let mut about = String::new();
    let mut annotations: HashMap<String, GeniusAnnotation> = HashMap::new();
    let mut cloudflare_blocked = false;
    let mut used_api_token = false;

    if let Some(tok) = token {
        // Official free api.genius.com path (never blocked by Cloudflare)
        let mut token_failed_auth = false;
        for q in &queries {
            let search_url = format!("{GENIUS_API_BASE}/search?q={}", urlencoding::encode(q));
            if let Ok(resp) = client
                .get(&search_url)
                .header("Authorization", format!("Bearer {tok}"))
                .header("User-Agent", USER_AGENT)
                .timeout(Duration::from_secs(8))
                .send()
                .await
            {
                let st = resp.status().as_u16();
                if st == 401 || st == 403 {
                    token_failed_auth = true;
                    break;
                }
                if resp.status().is_success() {
                    used_api_token = true;
                    if let Ok(val) = resp.json::<Value>().await {
                        if let Some(hits) =
                            val.pointer("/response/hits").and_then(|v| v.as_array())
                        {
                            if let Some(hit) = pick_genius_hit(hits, track) {
                                song_id = hit.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                                song_title = hit
                                    .get("title")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(&track.title)
                                    .to_string();
                                song_artist = hit
                                    .pointer("/primary_artist/name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(&track.artist)
                                    .to_string();
                                song_url = hit
                                    .get("url")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                break;
                            }
                        }
                    }
                }
            }
        }
        if song_id > 0 && !token_failed_auth {
            let (song_res, ref_res) = tokio::join!(
                client
                    .get(format!("{GENIUS_API_BASE}/songs/{song_id}?text_format=plain"))
                    .header("Authorization", format!("Bearer {tok}"))
                    .header("User-Agent", USER_AGENT)
                    .timeout(Duration::from_secs(8))
                    .send(),
                client
                    .get(format!(
                        "{GENIUS_API_BASE}/referents?song_id={song_id}&text_format=dom,plain&per_page=50"
                    ))
                    .header("Authorization", format!("Bearer {tok}"))
                    .header("User-Agent", USER_AGENT)
                    .timeout(Duration::from_secs(8))
                    .send()
            );
            if let Ok(r) = song_res {
                if let Ok(v) = r.json::<Value>().await {
                    about = v
                        .pointer("/response/song/description/plain")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if about == "?" {
                        about.clear();
                    }
                }
            }
            if let Ok(r) = ref_res {
                if let Ok(v) = r.json::<Value>().await {
                    annotations = parse_referents_json(&v);
                }
            }
        }
    }

    // Keyless public genius.com/api fallback (runs if no token, invalid token, or API search missed)
    if song_id == 0 {
        for q in &queries {
            let search_url = format!(
                "{GENIUS_WEB_API_BASE}/search/multi?per_page=5&q={}",
                urlencoding::encode(q)
            );
            match client
                .get(&search_url)
                .header("User-Agent", BROWSER_UA)
                .header("Accept", "application/json")
                .header("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8,en;q=0.7")
                .timeout(Duration::from_secs(7))
                .send()
                .await
            {
                Ok(resp) => {
                    let st = resp.status().as_u16();
                    if matches!(st, 403 | 429 | 503) {
                        cloudflare_blocked = true;
                        break;
                    } else if resp.status().is_success() {
                        if let Ok(val) = resp.json::<Value>().await {
                            let mut hits = Vec::new();
                            if let Some(sections) = val
                                .pointer("/response/sections")
                                .and_then(|v| v.as_array())
                            {
                                for sec in sections {
                                    if matches!(
                                        sec.get("type").and_then(|v| v.as_str()),
                                        Some("top_hit" | "song")
                                    ) {
                                        if let Some(arr) =
                                            sec.get("hits").and_then(|v| v.as_array())
                                        {
                                            hits.extend(arr.iter().cloned());
                                        }
                                    }
                                }
                            }
                            if let Some(hit) = pick_genius_hit(&hits, track) {
                                song_id = hit.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                                song_title = hit
                                    .get("title")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(&track.title)
                                    .to_string();
                                song_artist = hit
                                    .pointer("/primary_artist/name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(&track.artist)
                                    .to_string();
                                song_url = hit
                                    .get("url")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                break;
                            }
                        }
                    }
                }
                Err(_) => {
                    cloudflare_blocked = true;
                    break;
                }
            }
        }
        if song_id > 0 {
            let (song_res, ref_res) = tokio::join!(
                client
                    .get(format!("{GENIUS_WEB_API_BASE}/songs/{song_id}?text_format=plain"))
                    .header("User-Agent", BROWSER_UA)
                    .timeout(Duration::from_secs(7))
                    .send(),
                client
                    .get(format!(
                        "{GENIUS_WEB_API_BASE}/referents?song_id={song_id}&text_format=dom,plain&per_page=50"
                    ))
                    .header("User-Agent", BROWSER_UA)
                    .timeout(Duration::from_secs(7))
                    .send()
            );
            if let Ok(r) = song_res {
                if matches!(r.status().as_u16(), 403 | 429 | 503) {
                    cloudflare_blocked = true;
                } else if let Ok(v) = r.json::<Value>().await {
                    about = v
                        .pointer("/response/song/description/plain")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if about == "?" {
                        about.clear();
                    }
                }
            }
            if let Ok(r) = ref_res {
                if let Ok(v) = r.json::<Value>().await {
                    annotations = parse_referents_json(&v);
                }
            }
        }
    }

    let mut lines: Vec<GeniusLine> = Vec::new();
    if !song_url.is_empty() {
        match client
            .get(&song_url)
            .header("User-Agent", BROWSER_UA)
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8,en;q=0.7")
            .timeout(Duration::from_secs(9))
            .send()
            .await
        {
            Ok(resp) => {
                let st = resp.status().as_u16();
                if matches!(st, 403 | 429 | 503) {
                    cloudflare_blocked = true;
                } else if resp.status().is_success() {
                    if let Ok(html) = resp.text().await {
                        lines = parse_genius_lyrics_html(&html);
                        if lines.is_empty() {
                            cloudflare_blocked = true;
                        }
                    }
                } else {
                    cloudflare_blocked = true;
                }
            }
            Err(_) => {
                cloudflare_blocked = true;
            }
        }
    }

    // Prepare LRCLIB plain fallback lines (attached to Genius annotations) in case WebView2 also cannot reach Genius
    let mut fallback_lines: Vec<GeniusLine> = Vec::new();
    if lines.is_empty() && (!annotations.is_empty() || !about.is_empty()) {
        if let Some(lrc) = db.get_lyrics(&track.id) {
            let plain_opt = lrc
                .plain_lyrics
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.to_string())
                .or_else(|| {
                    lrc.synced_lrc.as_deref().map(|s| {
                        static TS_RE: Lazy<Regex> =
                            Lazy::new(|| Regex::new(r"\[[^\]]*\]").unwrap());
                        s.lines()
                            .map(|l| TS_RE.replace_all(l, "").trim().to_string())
                            .filter(|l| !l.is_empty())
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                });
            if let Some(plain) = plain_opt.filter(|s| !s.trim().is_empty()) {
                fallback_lines = attach_referents_to_plain(&plain, &annotations);
            }
        }
    }

    // Request WebView2 fetch whenever Cloudflare blocked us OR song was found but lyrics HTML could not be scraped directly
    if lines.is_empty() && (cloudflare_blocked || song_id > 0) {
        return Ok(json!({
            "track_id": track.id,
            "song_id": song_id,
            "title": song_title,
            "artist": song_artist,
            "url": song_url,
            "about": about,
            "lines": fallback_lines,
            "annotations": annotations,
            "search_query": queries.get(1).cloned().unwrap_or(query),
            "status": "needs_webview",
            "source": if used_api_token { "genius_api" } else { "genius" }
        }));
    }

    if lines.is_empty() && !fallback_lines.is_empty() {
        lines = fallback_lines;
    }

    let status = if !lines.is_empty() || !about.is_empty() {
        "found"
    } else {
        "not_found"
    };
    let entry = GeniusCacheEntry {
        track_id: track.id.clone(),
        song_id,
        title: song_title,
        artist: song_artist,
        url: song_url,
        about,
        lyrics_html: String::new(),
        lines_json: serde_json::to_string(&lines).unwrap_or_else(|_| "[]".into()),
        annotations_json: serde_json::to_string(&annotations).unwrap_or_else(|_| "{}".into()),
        status: status.to_string(),
        source: if used_api_token {
            "genius_api".to_string()
        } else {
            "genius".to_string()
        },
        updated_at: now,
    };
    db.save_genius_cache(&entry);
    Ok(genius_entry_to_json(&entry))
}

pub fn save_genius_from_webview(db: &MusicDb, track_id: &str, payload: &Value) -> Value {
    let song_id = payload.get("song_id").and_then(|v| v.as_i64()).unwrap_or(0);
    let title = payload
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let artist = payload
        .get("artist")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let url = payload
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let mut about = payload
        .get("about")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if about == "?" {
        about.clear();
    }
    let lyrics_html = payload
        .get("lyrics_html")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let lines_val = if let Some(arr) = payload.get("lines").and_then(|v| v.as_array()) {
        if !arr.is_empty() {
            Value::Array(arr.clone())
        } else if !lyrics_html.is_empty() {
            serde_json::to_value(parse_genius_lyrics_html(&lyrics_html)).unwrap_or_else(|_| json!([]))
        } else {
            json!([])
        }
    } else if !lyrics_html.is_empty() {
        serde_json::to_value(parse_genius_lyrics_html(&lyrics_html)).unwrap_or_else(|_| json!([]))
    } else {
        json!([])
    };

    let annotations_val = payload
        .get("annotations")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));

    let has_content = lines_val
        .as_array()
        .is_some_and(|a| !a.is_empty())
        || !about.is_empty();
    let status = if has_content { "found" } else { "not_found" };

    let entry = GeniusCacheEntry {
        track_id: track_id.to_string(),
        song_id,
        title,
        artist,
        url,
        about,
        lyrics_html: String::new(),
        lines_json: serde_json::to_string(&lines_val).unwrap_or_else(|_| "[]".into()),
        annotations_json: serde_json::to_string(&annotations_val).unwrap_or_else(|_| "{}".into()),
        status: status.to_string(),
        source: "genius".to_string(),
        updated_at: now_ms(),
    };
    db.save_genius_cache(&entry);
    genius_entry_to_json(&entry)
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_nested_lyrics_container_without_truncation_or_header_junk() {
        let html = r#"
        <html><body>
          <div data-lyrics-container="true">
            <div data-exclude-from-selection="true" class="LyricsHeader__Container-sc-123">
              <div>182 Contributors</div>
              <div>TranslationsEnglish</div>
            </div>
            [Куплет 1: 5opka]<br/>
            <a href="/111111/song/first"><span>Первая строка куплета</span></a><br/>
            Вторая строка куплета
          </div>
          <div data-lyrics-container="true">
            [Бридж]<br/>
            <a href="/222222/song/bridge">Строка бриджа</a><br/>
            You might also like
          </div>
        </body></html>"#;

        let lines = parse_genius_lyrics_html(html);
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert!(texts.contains(&"[Куплет 1: 5opka]"), "missing verse 1: {texts:?}");
        assert!(texts.contains(&"Первая строка куплета"), "missing line 1: {texts:?}");
        assert!(texts.contains(&"Вторая строка куплета"), "missing line 2: {texts:?}");
        assert!(texts.contains(&"[Бридж]"), "missing bridge: {texts:?}");
        assert!(texts.contains(&"Строка бриджа"), "missing bridge line: {texts:?}");
        assert!(!texts.iter().any(|t| t.contains("Contributors") || t.contains("Translations")));
        assert!(!texts.iter().any(|t| t.contains("You might also like")));
        assert_eq!(lines[1].referent_id.as_deref(), Some("111111"));
    }

    #[test]
    fn converts_genius_dom_to_safe_html_with_images_and_blocks_xss() {
        let dom = json!({
            "tag": "root",
            "children": [
                {
                    "tag": "p",
                    "children": [
                        "Обычный текст и ",
                        { "tag": "strong", "children": ["жирный"] },
                        " ",
                        { "tag": "a", "attributes": { "href": "javascript:alert(1)" }, "children": ["опасная ссылка"] },
                        " ",
                        { "tag": "a", "attributes": { "href": "https://genius.com/test" }, "children": ["нормальная ссылка"] }
                    ]
                },
                {
                    "tag": "img",
                    "attributes": { "src": "https://images.genius.com/photo.jpg", "alt": "Фото" }
                },
                {
                    "tag": "script",
                    "children": ["alert('xss')"]
                }
            ]
        });

        let (html, images) = genius_dom_to_safe_html(&dom);
        assert_eq!(images, vec!["https://images.genius.com/photo.jpg".to_string()]);
        assert!(html.contains("<strong>жирный</strong>"));
        assert!(html.contains("<img src=\"https://images.genius.com/photo.jpg\""));
        assert!(html.contains("data-action=\"open-genius-url\""));
        assert!(!html.contains("javascript:"));
        assert!(!html.contains("<script"));
    }
}
