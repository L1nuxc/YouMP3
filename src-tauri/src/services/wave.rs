use crate::db::MusicDb;
use crate::models::{GraphNeighbor, SeedArtist, Track, TrackFeatures, UserProfile};
use crate::services::catalog::{CatalogArtist, CatalogService};
use crate::utils::artist_search::{artist_key, fold_yo};
use crate::utils::now_ms;
use anyhow::Result;
use once_cell::sync::Lazy;
use rand::seq::SliceRandom;
use rand::Rng;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

const GRAPH_CACHE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000; // 7 days
const RADIO_CACHE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000; // 7 days
const YTMUSIC_SEARCH_URL: &str = "https://music.youtube.com/youtubei/v1/search?prettyPrint=false";
const YTMUSIC_NEXT_URL: &str = "https://music.youtube.com/youtubei/v1/next?prettyPrint=false";
const YTMUSIC_BROWSE_URL: &str = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";

static MUSICMAP_LINK_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)<a[^>]*class=["']S["'][^>]*>([^<]+)</a>"#).unwrap());

const WAVE_NOISE_KEYWORDS: &[&str] = &[
    "karaoke",
    "караоке",
    "tribute",
    "ringtone",
    "рингтон",
    "8d audio",
    "slowed",
    "sped up",
    "nightcore",
    "lullaby version",
    "originally performed",
    "made famous by",
    "cover version",
    "backing track",
    "minus one",
    "минусовка",
];

const CALM_TITLE_HINTS: &[&str] = &[
    "acoustic",
    "unplugged",
    "piano",
    "ballad",
    "interlude",
    "stripped",
    "chill",
    "ambient",
    "акустика",
    "акустическая",
];

const SAD_TITLE_HINTS: &[&str] = &[
    "sad",
    "lonely",
    "tears",
    "cry",
    "rain",
    "broken",
    "miss",
    "goodbye",
    "empty",
    "hurt",
    "pain",
    "sorry",
    "melancholy",
    "ballad",
    "acoustic",
    "груст",
    "тоск",
    "боль",
    "слёз",
    "слез",
    "один",
    "дожд",
    "прощай",
    "пустот",
    "холод",
    "ночь",
    "осень",
];

const WORK_TITLE_HINTS: &[&str] = &[
    "ambient",
    "lofi",
    "lo-fi",
    "instrumental",
    "chill",
    "study",
    "focus",
    "flow",
    "theme",
    "soundtrack",
    "beat",
    "beats",
    "interlude",
    "synth",
    "deep",
];

const INSTRUMENTAL_HINTS: &[&str] = &[
    "instrumental",
    "инструментал",
    "без слов",
    "piano",
    "ambient",
    "lo-fi",
    "lofi",
    "soundtrack",
    "original score",
    "ost",
    "interlude",
    "overture",
    "nocturne",
    "etude",
    "prelude",
    "beat",
    "type beat",
    "chillhop",
    "synthwave",
    "post-rock",
    "minimal",
    "guitar solo",
    "acoustic version",
    "orchestral",
];

const CALM_TAGS: &[&str] = &[
    "chill",
    "chillout",
    "mellow",
    "acoustic",
    "ambient",
    "ballad",
    "melancholic",
    "sad",
    "downtempo",
    "soft",
    "dream pop",
    "lo-fi",
    "lofi",
    "relax",
    "calm",
    "soul",
    "slow",
    "quiet",
];

const SAD_TAGS: &[&str] = &[
    "sad",
    "melancholic",
    "melancholy",
    "depressive",
    "heartbreak",
    "emotional",
    "ballad",
    "dark",
    "gloomy",
    "bittersweet",
    "slowcore",
    "emo",
    "post-punk",
    "shoegaze",
    "dream pop",
    "indie",
    "acoustic",
];

const ENERGETIC_TAGS: &[&str] = &[
    "energetic",
    "upbeat",
    "dance",
    "party",
    "workout",
    "hype",
    "fast",
    "electronic",
    "edm",
    "drum and bass",
    "punk",
    "hard rock",
    "trap",
    "club",
    "electro",
    "house",
    "techno",
    "phonk",
];

const FOCUS_TAGS: &[&str] = &[
    "ambient",
    "instrumental",
    "lo-fi",
    "lofi",
    "chillout",
    "study",
    "focus",
    "post-rock",
    "atmospheric",
    "electronic",
    "downtempo",
    "minimal",
    "synthwave",
    "trip-hop",
];

const WORK_TAGS: &[&str] = &[
    "focus",
    "study",
    "work",
    "coding",
    "lo-fi",
    "lofi",
    "electronic",
    "deep house",
    "synthwave",
    "ambient",
    "downtempo",
    "instrumental",
    "chillout",
    "indie",
    "trip-hop",
    "minimal",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveSources {
    pub deezer: bool,
    pub ytmusic: bool,
    pub playlists: bool,
    pub musicmap: bool,
}

impl Default for WaveSources {
    fn default() -> Self {
        Self {
            deezer: true,
            ytmusic: true,
            playlists: true,
            musicmap: true,
        }
    }
}

impl WaveSources {
    pub fn from_query_or_pref(query_val: Option<&str>, pref_json: Option<&str>) -> Self {
        if let Some(raw) = query_val.map(str::trim).filter(|s| !s.is_empty()) {
            let set: HashSet<String> = raw
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            let mut s = Self {
                deezer: set.contains("deezer"),
                ytmusic: set.contains("ytmusic"),
                playlists: set.contains("playlists"),
                musicmap: set.contains("musicmap"),
            };
            if !s.any_enabled() {
                s.deezer = true;
            }
            return s;
        }
        if let Some(raw_json) = pref_json.map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(v) = serde_json::from_str::<Value>(raw_json) {
                let mut s = Self {
                    deezer: v.get("deezer").and_then(|x| x.as_bool()).unwrap_or(true),
                    ytmusic: v.get("ytmusic").and_then(|x| x.as_bool()).unwrap_or(true),
                    playlists: v.get("playlists").and_then(|x| x.as_bool()).unwrap_or(true),
                    musicmap: v.get("musicmap").and_then(|x| x.as_bool()).unwrap_or(true),
                };
                if !s.any_enabled() {
                    s.deezer = true;
                }
                return s;
            }
        }
        Self::default()
    }

    pub fn any_enabled(&self) -> bool {
        self.deezer || self.ytmusic || self.playlists || self.musicmap
    }

    pub fn active_names(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.deezer {
            out.push("deezer");
        }
        if self.ytmusic {
            out.push("ytmusic");
        }
        if self.playlists {
            out.push("playlists");
        }
        if self.musicmap {
            out.push("musicmap");
        }
        out
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveParams {
    pub character: String, // "familiar" | "balance" | "discovery"
    pub mood: String,      // "any" | "calm" | "energetic" | "focus" | "sad" | "work"
    pub language: String,  // "any" | "ru" | "foreign" | "instrumental"
    pub exclude_ids: Vec<String>,
    pub session_id: String,
    pub session_liked_artists: Vec<i64>,
    pub session_skipped_artists: Vec<i64>,
    pub seed_artist_id: Option<i64>,
    pub seed_playlist_id: Option<String>,
    pub sources: WaveSources,
}

impl WaveParams {
    pub fn from_query(params: &HashMap<String, String>, saved_sources_pref: Option<&str>) -> Self {
        let raw_mood = params.get("mood").map(|s| s.as_str()).unwrap_or("");
        let raw_char = params.get("character").map(|s| s.as_str()).unwrap_or("");
        let raw_lang = params.get("language").map(|s| s.as_str()).unwrap_or("any");

        let character = match raw_char {
            "familiar" | "balance" | "discovery" => raw_char.to_string(),
            _ => match raw_mood {
                "familiar" => "familiar".to_string(),
                "discovery" => "discovery".to_string(),
                _ => "balance".to_string(),
            },
        };

        let mood = match raw_mood {
            "calm" | "chill" => "calm".to_string(),
            "energetic" | "energy" => "energetic".to_string(),
            "focus" => "focus".to_string(),
            "sad" => "sad".to_string(),
            "work" => "work".to_string(),
            "any" | "mix" | "familiar" | "discovery" | "" => "any".to_string(),
            _ => "any".to_string(),
        };

        let language = match raw_lang {
            "ru" | "foreign" | "instrumental" | "any" => raw_lang.to_string(),
            _ => "any".to_string(),
        };

        let parse_str_list = |key: &str| -> Vec<String> {
            params
                .get(key)
                .map(|s| {
                    s.split(',')
                        .map(|x| x.trim().to_string())
                        .filter(|x| !x.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };

        let parse_id_list = |key: &str| -> Vec<i64> {
            params
                .get(key)
                .map(|s| {
                    s.split(',')
                        .filter_map(|x| x.trim().parse::<i64>().ok())
                        .filter(|&n| n > 0)
                        .collect()
                })
                .unwrap_or_default()
        };

        let seed_artist_id = params
            .get("seed_artist")
            .and_then(|s| s.trim().parse::<i64>().ok())
            .filter(|&n| n > 0);
        let seed_playlist_id = params
            .get("seed_playlist")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let session_id = params
            .get("session")
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("w{}", now_ms()));

        let sources = WaveSources::from_query_or_pref(
            params.get("sources").map(|s| s.as_str()),
            saved_sources_pref,
        );

        Self {
            character,
            mood,
            language,
            exclude_ids: parse_str_list("exclude"),
            session_id,
            session_liked_artists: parse_id_list("session_liked"),
            session_skipped_artists: parse_id_list("session_skipped"),
            seed_artist_id,
            seed_playlist_id,
            sources,
        }
    }
}

#[derive(Debug, Clone)]
struct Candidate {
    track: Track,
    base_score: f64,
    source_kind: &'static str,
    sources: HashSet<&'static str>,
    reason: String,
    is_familiar_artist: bool,
    is_heard_track: bool,
}

fn norm_title(s: &str) -> String {
    let folded = fold_yo(s).to_lowercase();
    let mut out = String::with_capacity(folded.len());
    let mut last_space = true;
    for ch in folded.nfkd() {
        let cp = ch as u32;
        if (0x0300..=0x036F).contains(&cp) {
            continue;
        }
        if ch.is_alphanumeric() {
            out.push(ch);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

fn has_cyrillic(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c, '\u{0410}'..='\u{044F}' | '\u{0401}' | '\u{0451}'))
}

fn is_noise_track(title: &str, allow_instrumental_version: bool) -> bool {
    let lower = title.to_lowercase();
    if !allow_instrumental_version && lower.contains("instrumental version") {
        return true;
    }
    WAVE_NOISE_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn is_russian_track(track: &Track, catalog: &CatalogService) -> bool {
    has_cyrillic(&track.title)
        || has_cyrillic(&track.artist)
        || catalog.is_known_ru_artist(track.artist_id)
        || track
            .contributors
            .iter()
            .any(|c| has_cyrillic(&c.name) || catalog.is_known_ru_artist(c.id))
}

fn is_instrumental_track(
    track: &Track,
    feat: Option<&TrackFeatures>,
    instrumental_ids: &HashSet<String>,
) -> bool {
    if instrumental_ids.contains(&track.id) {
        return true;
    }
    let title_lower = track.title.to_lowercase();
    let album_lower = track.album.to_lowercase();
    if INSTRUMENTAL_HINTS
        .iter()
        .any(|h| title_lower.contains(h) || album_lower.contains(h))
    {
        return true;
    }
    if let Some(f) = feat {
        if f.tags.iter().any(|t| {
            let tl = t.to_lowercase();
            tl.contains("instrumental")
                || tl.contains("ambient")
                || tl.contains("lo-fi")
                || tl.contains("lofi")
                || tl.contains("soundtrack")
                || tl.contains("piano")
                || tl.contains("synthwave")
                || tl.contains("post-rock")
        }) {
            return true;
        }
    }
    false
}

/// Weighted sampling without replacement across ALL user taste seeds.
fn weighted_sample_seeds(
    seeds: &[SeedArtist],
    count: usize,
    recent_artist_counts: &HashMap<i64, i64>,
    session_liked: &HashSet<i64>,
    session_skipped: &HashSet<i64>,
) -> Vec<SeedArtist> {
    if seeds.is_empty() || count == 0 {
        return vec![];
    }
    let mut pool: Vec<(SeedArtist, f64)> = seeds
        .iter()
        .map(|s| {
            let base = (s.weight.max(1) as f64).powf(0.72);
            let fatigue_cnt = *recent_artist_counts.get(&s.id).unwrap_or(&0) as f64;
            let fatigue = 1.0 / (1.0 + 0.75 * fatigue_cnt);
            let session_mult = if session_liked.contains(&s.id) {
                2.5
            } else if session_skipped.contains(&s.id) {
                0.12
            } else {
                1.0
            };
            (s.clone(), (base * fatigue * session_mult).max(0.05))
        })
        .collect();

    let mut rng = rand::thread_rng();
    let mut chosen = Vec::with_capacity(count.min(pool.len()));
    while chosen.len() < count && !pool.is_empty() {
        let total: f64 = pool.iter().map(|(_, w)| *w).sum();
        if total <= 0.0 {
            break;
        }
        let mut pick = rng.gen::<f64>() * total;
        let mut idx = pool.len() - 1;
        for (i, (_, w)) in pool.iter().enumerate() {
            pick -= *w;
            if pick <= 0.0 {
                idx = i;
                break;
            }
        }
        let (seed, _) = pool.swap_remove(idx);
        chosen.push(seed);
    }
    chosen
}

fn score_mood(track: &Track, feat: Option<&TrackFeatures>, mood: &str) -> f64 {
    if mood == "any" {
        return 0.0;
    }
    let title_lower = track.title.to_lowercase();
    let bpm = feat.map(|f| f.bpm).unwrap_or(0.0);
    let gain = feat.map(|f| f.gain).unwrap_or(0.0);
    let tags: Vec<String> = feat
        .map(|f| f.tags.iter().map(|t| t.to_lowercase()).collect())
        .unwrap_or_default();

    let has_tag = |list: &[&str]| -> bool {
        tags.iter()
            .any(|t| list.iter().any(|kw| t == kw || t.contains(kw)))
    };

    match mood {
        "calm" => {
            let mut s = 0.0;
            if bpm > 0.0 {
                if (55.0..=104.0).contains(&bpm) {
                    s += 2.6;
                } else if (104.0..=115.0).contains(&bpm) {
                    s += 0.6;
                } else if bpm > 128.0 {
                    s -= 2.4;
                } else if bpm > 115.0 {
                    s -= 0.9;
                }
            }
            if gain != 0.0 {
                if gain >= -7.5 {
                    s += 1.4;
                } else if gain <= -11.5 {
                    s -= 0.9;
                }
            }
            if CALM_TITLE_HINTS.iter().any(|h| title_lower.contains(h)) {
                s += 1.5;
            }
            if has_tag(CALM_TAGS) {
                s += 2.2;
            }
            if has_tag(ENERGETIC_TAGS) {
                s -= 1.8;
            }
            if track.duration_sec >= 210.0 && track.duration_sec <= 390.0 {
                s += 0.35;
            }
            s
        }
        "sad" => {
            let mut s = 0.0;
            if bpm > 0.0 {
                if (56.0..=102.0).contains(&bpm) {
                    s += 2.8;
                } else if (102.0..=114.0).contains(&bpm) {
                    s += 0.8;
                } else if bpm > 130.0 {
                    s -= 2.6;
                } else if bpm > 118.0 {
                    s -= 1.2;
                }
            }
            if gain != 0.0 {
                if gain >= -8.0 {
                    s += 1.1;
                } else if gain <= -12.0 {
                    s -= 1.0;
                }
            }
            if SAD_TITLE_HINTS.iter().any(|h| title_lower.contains(h)) {
                s += 2.0;
            }
            if CALM_TITLE_HINTS.iter().any(|h| title_lower.contains(h)) {
                s += 0.9;
            }
            if has_tag(SAD_TAGS) {
                s += 2.5;
            }
            if has_tag(ENERGETIC_TAGS) {
                s -= 2.2;
            }
            if track.duration_sec >= 185.0 && track.duration_sec <= 360.0 {
                s += 0.35;
            }
            s
        }
        "energetic" => {
            let mut s = 0.0;
            if bpm > 0.0 {
                if (118.0..=172.0).contains(&bpm) {
                    s += 2.6;
                } else if (108.0..118.0).contains(&bpm) {
                    s += 0.7;
                } else if bpm < 95.0 {
                    s -= 2.2;
                }
            }
            if gain != 0.0 {
                if gain <= -9.5 {
                    s += 1.2;
                } else if gain >= -5.5 {
                    s -= 1.1;
                }
            }
            if has_tag(ENERGETIC_TAGS) {
                s += 2.2;
            }
            if has_tag(CALM_TAGS) || has_tag(SAD_TAGS) {
                s -= 1.6;
            }
            if CALM_TITLE_HINTS.iter().any(|h| title_lower.contains(h)) {
                s -= 1.4;
            }
            s
        }
        "focus" => {
            let mut s = 0.0;
            if bpm > 0.0 {
                if (76.0..=122.0).contains(&bpm) {
                    s += 1.6;
                } else if bpm > 142.0 {
                    s -= 1.8;
                }
            }
            if gain != 0.0 && (-10.5..=-4.5).contains(&gain) {
                s += 0.8;
            }
            if !track.is_explicit {
                s += 0.35;
            }
            if has_tag(FOCUS_TAGS) {
                s += 2.2;
            }
            if CALM_TITLE_HINTS.iter().any(|h| title_lower.contains(h)) {
                s += 0.8;
            }
            s
        }
        "work" => {
            let mut s = 0.0;
            if bpm > 0.0 {
                if (84.0..=126.0).contains(&bpm) {
                    s += 2.1;
                } else if bpm < 68.0 {
                    s -= 1.2;
                } else if bpm > 145.0 {
                    s -= 1.8;
                }
            }
            if gain != 0.0 && (-10.8..=-5.0).contains(&gain) {
                s += 0.9;
            }
            if !track.is_explicit {
                s += 0.55;
            }
            if WORK_TITLE_HINTS.iter().any(|h| title_lower.contains(h)) {
                s += 1.4;
            }
            if has_tag(WORK_TAGS) || has_tag(FOCUS_TAGS) {
                s += 2.1;
            }
            s
        }
        _ => 0.0,
    }
}

fn score_language(
    track: &Track,
    language: &str,
    feat: Option<&TrackFeatures>,
    instrumental_ids: &HashSet<String>,
    catalog: &CatalogService,
) -> f64 {
    match language {
        "ru" => {
            if is_russian_track(track, catalog) {
                2.8
            } else {
                -5.0
            }
        }
        "foreign" => {
            if is_russian_track(track, catalog) {
                -5.5
            } else {
                1.2
            }
        }
        "instrumental" => {
            if is_instrumental_track(track, feat, instrumental_ids) {
                4.2
            } else {
                -4.8
            }
        }
        _ => 0.0,
    }
}

// ============================================================================
// Multi-Source Free Keyless Recommendation Providers
// ============================================================================

fn ytmusic_context() -> Value {
    json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": "1.20250401.01.00",
            "hl": "ru",
            "gl": "RU"
        }
    })
}

fn collect_yt_nodes<'a>(root: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match root {
        Value::Array(arr) => {
            for item in arr {
                collect_yt_nodes(item, key, out);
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
                    collect_yt_nodes(v, key, out);
                }
            }
        }
        _ => {}
    }
}

fn runs_text(val: &Value) -> String {
    val.get("runs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Extract (title, artist) pairs from a YouTube Music `/next` RDAMVM radio response.
fn extract_ytmusic_radio_tracks(val: &Value) -> Vec<(String, String)> {
    let mut renderers = Vec::new();
    collect_yt_nodes(val, "playlistPanelVideoRenderer", &mut renderers);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for r in renderers {
        let title = r.get("title").map(runs_text).unwrap_or_default();
        let artist = r
            .get("shortBylineText")
            .or_else(|| r.get("longBylineText"))
            .and_then(|v| v.get("runs"))
            .and_then(|a| a.as_array())
            .and_then(|arr| arr.first())
            .and_then(|first| first.get("text"))
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if title.is_empty() || artist.is_empty() || is_noise_track(&title, false) {
            continue;
        }
        let sig = format!("{}|{}", artist_key(&artist), norm_title(&title));
        if seen.insert(sig) {
            out.push((title, artist));
        }
    }
    out
}

/// Extract "Fans might also like" / "Поклонникам также нравится" artist names from a YTMusic artist browse page.
fn extract_ytmusic_similar_artists(val: &Value) -> Vec<String> {
    let mut carousels = Vec::new();
    collect_yt_nodes(val, "musicCarouselShelfRenderer", &mut carousels);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for shelf in carousels {
        let heading = shelf
            .pointer("/header/musicCarouselShelfBasicHeaderRenderer/title")
            .map(runs_text)
            .unwrap_or_default()
            .to_lowercase();
        let is_similar = heading.contains("also like")
            || heading.contains("поклонникам")
            || heading.contains("похожи")
            || heading.contains("similar");
        if !is_similar {
            continue;
        }
        let mut cards = Vec::new();
        collect_yt_nodes(shelf, "musicTwoRowItemRenderer", &mut cards);
        for card in cards {
            let name = card.get("title").map(runs_text).unwrap_or_default();
            let key = artist_key(&name);
            if !name.is_empty() && !key.is_empty() && seen.insert(key) {
                out.push(name);
            }
        }
    }
    out
}

/// Parse Music-Map HTML (`<a id="s..." class="S">Artist Name</a>`) into similar artist names.
pub fn parse_musicmap_html(html: &str, seed_name: &str) -> Vec<String> {
    let seed_key = artist_key(seed_name);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (idx, caps) in MUSICMAP_LINK_RE.captures_iter(html).enumerate() {
        let raw = caps.get(1).map(|m| m.as_str()).unwrap_or("").trim();
        let decoded = raw
            .replace("&amp;", "&")
            .replace("&#39;", "'")
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">");
        if decoded.is_empty() {
            continue;
        }
        let k = artist_key(&decoded);
        if idx == 0 || k.is_empty() || k == seed_key {
            continue;
        }
        if seen.insert(k) {
            out.push(decoded);
        }
    }
    out
}

/// Resolve an artist name to a Deezer artist (exact/normalized artist_key match).
async fn resolve_artist_on_deezer(
    catalog: &CatalogService,
    name: &str,
    exclude_artist_id: i64,
) -> Option<CatalogArtist> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let res = catalog
        .fetch_deezer(format!(
            "/search/artist?q={}&limit=3",
            urlencoding::encode(trimmed)
        ))
        .await
        .ok()?;
    let target_key = artist_key(trimmed);
    let arr = res.get("data")?.as_array()?;
    for item in arr {
        let a = CatalogService::normalize_deezer_artist_pub(item);
        if a.id > 0 && a.id != exclude_artist_id && artist_key(&a.name) == target_key {
            return Some(a);
        }
    }
    None
}

/// Resolve a `(title, artist)` pair (e.g. from YouTube Music Radio) to a clean Deezer catalog Track.
async fn resolve_track_on_deezer(
    catalog: &CatalogService,
    title: &str,
    artist: &str,
    allow_instrumental: bool,
) -> Option<Track> {
    let q = format!("{} {}", artist.trim(), title.trim());
    let res = catalog
        .fetch_deezer(format!("/search/track?q={}&limit=5", urlencoding::encode(&q)))
        .await
        .ok()?;
    let arr = res.get("data")?.as_array()?;
    let want_title = norm_title(title);
    let want_artist = artist_key(artist);
    for raw in arr {
        let t = catalog.normalize_deezer_track(raw);
        if t.id.is_empty() || is_noise_track(&t.title, allow_instrumental) {
            continue;
        }
        let got_title = norm_title(&t.title);
        let got_artist = artist_key(&t.artist);
        let title_ok = !want_title.is_empty()
            && (got_title == want_title
                || got_title.contains(&want_title)
                || want_title.contains(&got_title));
        let artist_ok = !want_artist.is_empty()
            && (got_artist == want_artist
                || got_artist.contains(&want_artist)
                || want_artist.contains(&got_artist)
                || t.contributors
                    .iter()
                    .any(|c| artist_key(&c.name) == want_artist));
        if title_ok && artist_ok {
            return Some(t);
        }
    }
    None
}

/// Source 1: Deezer base related artists graph (cached 7d in SQLite).
async fn fetch_deezer_neighbors(
    catalog: &CatalogService,
    db: &MusicDb,
    artist_id: i64,
) -> Vec<GraphNeighbor> {
    let cached = db.get_cached_graph_neighbors_by_source(artist_id, "deezer", GRAPH_CACHE_TTL_MS);
    if !cached.is_empty() {
        return cached;
    }
    let mut neighbors = Vec::new();
    let mut seen = HashSet::new();
    if let Ok(val) = catalog
        .fetch_deezer(format!("/artist/{artist_id}/related?limit=18"))
        .await
    {
        if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
            for (idx, raw) in arr.iter().enumerate() {
                let a = CatalogService::normalize_deezer_artist_pub(raw);
                if a.id > 0 && a.id != artist_id && !a.name.is_empty() && seen.insert(a.id) {
                    let w = (1.0 - (idx as f64) * 0.035).max(0.35);
                    neighbors.push(GraphNeighbor {
                        artist_id: a.id,
                        name: a.name,
                        picture_url: a.picture_url,
                        weight: w,
                        source: "deezer".into(),
                    });
                }
            }
        }
    }
    if !neighbors.is_empty() {
        db.save_graph_neighbors(artist_id, "deezer", &neighbors);
    }
    neighbors
}

/// Source 2: YouTube Music InnerTube Radio (`RDAMVM`) + "Fans might also like" (keyless, SQLite-cached).
async fn fetch_ytmusic_signals(
    catalog: &CatalogService,
    db: &MusicDb,
    seed: &SeedArtist,
    allow_instrumental: bool,
) -> (Vec<GraphNeighbor>, Vec<Track>) {
    if seed.id <= 0 || seed.name.trim().is_empty() {
        return (vec![], vec![]);
    }
    let cached_nbrs =
        db.get_cached_graph_neighbors_by_source(seed.id, "ytmusic", GRAPH_CACHE_TTL_MS);
    let radio_key = format!("ytmusic:artist:{}", seed.id);
    let cached_tracks = db.get_wave_radio_cache(&radio_key, RADIO_CACHE_TTL_MS);
    if !cached_nbrs.is_empty() && cached_tracks.is_some() {
        return (cached_nbrs, cached_tracks.unwrap_or_default());
    }

    let client = catalog.http_client();
    // Step 1: Search YouTube Music for the artist to get a top song videoId + artist browseId
    let search_body = json!({
        "context": ytmusic_context(),
        "query": seed.name.trim()
    });
    let Ok(resp) = client
        .post(YTMUSIC_SEARCH_URL)
        .header("Origin", "https://music.youtube.com")
        .header("Referer", "https://music.youtube.com/")
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .json(&search_body)
        .timeout(Duration::from_millis(3200))
        .send()
        .await
    else {
        return (cached_nbrs, cached_tracks.unwrap_or_default());
    };
    if !resp.status().is_success() {
        return (cached_nbrs, cached_tracks.unwrap_or_default());
    }
    let Ok(search_json) = resp.json::<Value>().await else {
        return (cached_nbrs, cached_tracks.unwrap_or_default());
    };

    let mut video_id: Option<String> = None;
    let mut browse_id: Option<String> = None;
    let mut watch_nodes = Vec::new();
    collect_yt_nodes(&search_json, "watchEndpoint", &mut watch_nodes);
    for w in watch_nodes {
        if let Some(vid) = w.get("videoId").and_then(|v| v.as_str()) {
            if vid.len() == 11 {
                video_id = Some(vid.to_string());
                break;
            }
        }
    }
    let mut browse_nodes = Vec::new();
    collect_yt_nodes(&search_json, "browseEndpoint", &mut browse_nodes);
    for b in browse_nodes {
        if let Some(bid) = b.get("browseId").and_then(|v| v.as_str()) {
            if bid.starts_with("UC") {
                browse_id = Some(bid.to_string());
                break;
            }
        }
    }

    let need_tracks = cached_tracks.is_none();
    let need_nbrs = cached_nbrs.is_empty();

    let radio_fut = async {
        if !need_tracks {
            return cached_tracks.unwrap_or_default();
        }
        let Some(vid) = video_id else {
            return vec![];
        };
        let next_body = json!({
            "context": ytmusic_context(),
            "videoId": vid,
            "playlistId": format!("RDAMVM{vid}"),
            "isAudioOnly": true
        });
        let Ok(r) = client
            .post(YTMUSIC_NEXT_URL)
            .header("Origin", "https://music.youtube.com")
            .header("Referer", "https://music.youtube.com/")
            .json(&next_body)
            .timeout(Duration::from_millis(3200))
            .send()
            .await
        else {
            return vec![];
        };
        if !r.status().is_success() {
            return vec![];
        }
        let Ok(val) = r.json::<Value>().await else {
            return vec![];
        };
        let pairs = extract_ytmusic_radio_tracks(&val);
        let mapped: Vec<Track> = futures_util::future::join_all(
            pairs
                .into_iter()
                .take(10)
                .map(|(t, a)| async move {
                    resolve_track_on_deezer(catalog, &t, &a, allow_instrumental).await
                }),
        )
        .await
        .into_iter()
        .flatten()
        .collect();
        if !mapped.is_empty() {
            db.save_wave_radio_cache(&radio_key, "ytmusic", &mapped);
        }
        mapped
    };

    let fans_fut = async {
        if !need_nbrs {
            return cached_nbrs;
        }
        let Some(bid) = browse_id else {
            return vec![];
        };
        let browse_body = json!({
            "context": ytmusic_context(),
            "browseId": bid
        });
        let Ok(r) = client
            .post(YTMUSIC_BROWSE_URL)
            .header("Origin", "https://music.youtube.com")
            .header("Referer", "https://music.youtube.com/")
            .json(&browse_body)
            .timeout(Duration::from_millis(3200))
            .send()
            .await
        else {
            return vec![];
        };
        if !r.status().is_success() {
            return vec![];
        }
        let Ok(val) = r.json::<Value>().await else {
            return vec![];
        };
        let names = extract_ytmusic_similar_artists(&val);
        let resolved = futures_util::future::join_all(names.into_iter().take(6).enumerate().map(
            |(idx, name)| async move {
                let a = resolve_artist_on_deezer(catalog, &name, seed.id).await?;
                Some(GraphNeighbor {
                    artist_id: a.id,
                    name: a.name,
                    picture_url: a.picture_url,
                    weight: (1.15 - (idx as f64) * 0.08).max(0.55),
                    source: "ytmusic".into(),
                })
            },
        ))
        .await;
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for gn in resolved.into_iter().flatten() {
            if seen.insert(gn.artist_id) {
                out.push(gn);
            }
        }
        if !out.is_empty() {
            db.save_graph_neighbors(seed.id, "ytmusic", &out);
        }
        out
    };

    tokio::join!(fans_fut, radio_fut)
}

/// Source 3: Deezer Playlist Co-occurrence (real user playlists containing the seed artist, keyless, SQLite-cached).
async fn fetch_playlist_cooccurrence(
    catalog: &CatalogService,
    db: &MusicDb,
    seed: &SeedArtist,
    allow_instrumental: bool,
) -> (Vec<GraphNeighbor>, Vec<Track>) {
    if seed.id <= 0 || seed.name.trim().is_empty() {
        return (vec![], vec![]);
    }
    let cached_nbrs =
        db.get_cached_graph_neighbors_by_source(seed.id, "playlists", GRAPH_CACHE_TTL_MS);
    let cache_key = format!("playlists:artist:{}", seed.id);
    let cached_tracks = db.get_wave_radio_cache(&cache_key, RADIO_CACHE_TTL_MS);
    if !cached_nbrs.is_empty() && cached_tracks.is_some() {
        return (cached_nbrs, cached_tracks.unwrap_or_default());
    }

    let Ok(search) = catalog
        .fetch_deezer(format!(
            "/search/playlist?q={}&limit=8",
            urlencoding::encode(seed.name.trim())
        ))
        .await
    else {
        return (cached_nbrs, cached_tracks.unwrap_or_default());
    };
    let playlist_ids: Vec<i64> = search
        .get("data")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let id = p.get("id")?.as_i64()?;
                    let nb = p.get("nb_tracks").and_then(|v| v.as_i64()).unwrap_or(0);
                    if id > 0 && (8..=250).contains(&nb) {
                        Some(id)
                    } else {
                        None
                    }
                })
                .take(4)
                .collect()
        })
        .unwrap_or_default();

    if playlist_ids.is_empty() {
        return (cached_nbrs, cached_tracks.unwrap_or_default());
    }

    let pl_tracks_lists = futures_util::future::join_all(playlist_ids.into_iter().map(|pid| async move {
        catalog
            .fetch_deezer(format!("/playlist/{pid}/tracks?limit=50"))
            .await
            .ok()
            .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
            .unwrap_or_default()
    }))
    .await;

    let mut artist_cooc: HashMap<i64, (String, usize)> = HashMap::new();
    let mut track_cooc: HashMap<String, (Track, usize)> = HashMap::new();

    for raw_list in pl_tracks_lists {
        let mut tracks: Vec<Track> = raw_list
            .iter()
            .map(|r| catalog.normalize_deezer_track(r))
            .filter(|t| !t.id.is_empty() && !is_noise_track(&t.title, allow_instrumental))
            .collect();
        let has_seed = tracks.iter().any(|t| t.artist_id == seed.id);
        let weight_step = if has_seed { 2usize } else { 1usize };
        let mut seen_art_in_pl = HashSet::new();
        let mut seen_trk_in_pl = HashSet::new();
        for t in tracks.drain(..) {
            if t.artist_id > 0 && t.artist_id != seed.id && seen_art_in_pl.insert(t.artist_id) {
                artist_cooc
                    .entry(t.artist_id)
                    .and_modify(|e| e.1 += weight_step)
                    .or_insert_with(|| (t.artist.clone(), weight_step));
            }
            if t.artist_id != seed.id && seen_trk_in_pl.insert(t.id.clone()) {
                track_cooc
                    .entry(t.id.clone())
                    .and_modify(|e| e.1 += weight_step)
                    .or_insert((t, weight_step));
            }
        }
    }

    let mut ranked_artists: Vec<(i64, String, usize)> = artist_cooc
        .into_iter()
        .filter(|(_, (_, cnt))| *cnt >= 2)
        .map(|(aid, (name, cnt))| (aid, name, cnt))
        .collect();
    ranked_artists.sort_by(|a, b| b.2.cmp(&a.2));
    let neighbors: Vec<GraphNeighbor> = ranked_artists
        .into_iter()
        .take(12)
        .map(|(aid, name, cnt)| GraphNeighbor {
            artist_id: aid,
            name,
            picture_url: String::new(),
            weight: (0.55 + (cnt as f64) * 0.16).min(1.5),
            source: "playlists".into(),
        })
        .collect();

    let mut ranked_tracks: Vec<(Track, usize)> = track_cooc.into_values().collect();
    ranked_tracks.sort_by(|a, b| b.1.cmp(&a.1));
    let tracks: Vec<Track> = ranked_tracks
        .into_iter()
        .take(14)
        .map(|(t, _)| t)
        .collect();

    if !neighbors.is_empty() {
        db.save_graph_neighbors(seed.id, "playlists", &neighbors);
    }
    if !tracks.is_empty() {
        db.save_wave_radio_cache(&cache_key, "playlists", &tracks);
    }
    (neighbors, tracks)
}

/// Source 4: Music-Map similar artist graph (keyless, SQLite-cached; strong for foreign/indie/rock/electronic).
async fn fetch_musicmap_neighbors(
    catalog: &CatalogService,
    db: &MusicDb,
    seed: &SeedArtist,
) -> Vec<GraphNeighbor> {
    if seed.id <= 0 || seed.name.trim().is_empty() {
        return vec![];
    }
    let cached = db.get_cached_graph_neighbors_by_source(seed.id, "musicmap", GRAPH_CACHE_TTL_MS);
    if !cached.is_empty() {
        return cached;
    }

    let slug = seed
        .name
        .trim()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("+");
    let url = format!("https://www.music-map.com/{}", urlencoding::encode(&slug));
    let Ok(resp) = catalog
        .http_client()
        .get(&url)
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
        .timeout(Duration::from_millis(2400))
        .send()
        .await
    else {
        return vec![];
    };
    if !resp.status().is_success() {
        return vec![];
    }
    let Ok(html) = resp.text().await else {
        return vec![];
    };
    let names = parse_musicmap_html(&html, &seed.name);
    if names.is_empty() {
        return vec![];
    }

    let resolved = futures_util::future::join_all(names.into_iter().take(5).enumerate().map(
        |(idx, name)| async move {
            let a = resolve_artist_on_deezer(catalog, &name, seed.id).await?;
            Some(GraphNeighbor {
                artist_id: a.id,
                name: a.name,
                picture_url: a.picture_url,
                weight: (0.95 - (idx as f64) * 0.08).max(0.45),
                source: "musicmap".into(),
            })
        },
    ))
    .await;

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for gn in resolved.into_iter().flatten() {
        if seen.insert(gn.artist_id) {
            out.push(gn);
        }
    }
    if !out.is_empty() {
        db.save_graph_neighbors(seed.id, "musicmap", &out);
    }
    out
}

/// Select a diverse, non-repeating wave queue using stochastic Gumbel-top-k with strict artist spacing.
#[allow(clippy::too_many_arguments)]
fn select_diverse_wave(
    candidates: Vec<Candidate>,
    target_len: usize,
    character: &str,
    mood: &str,
    language: &str,
    features_map: &HashMap<String, TrackFeatures>,
    instrumental_ids: &HashSet<String>,
    recent_artist_counts: &HashMap<i64, i64>,
    session_liked_artists: &HashSet<i64>,
    session_skipped_artists: &HashSet<i64>,
    catalog: &CatalogService,
) -> Vec<(Track, String)> {
    let mut rng = rand::thread_rng();

    let temp = match character {
        "discovery" => 0.95,
        "familiar" => 0.72,
        _ => 0.85,
    };

    struct Scored {
        cand: Candidate,
        score: f64,
    }

    let mut scored: Vec<Scored> = candidates
        .into_iter()
        .map(|cand| {
            let feat = features_map.get(&cand.track.id);
            let m_score = score_mood(&cand.track, feat, mood);
            let l_score = score_language(&cand.track, language, feat, instrumental_ids, catalog);

            // Multi-source ensemble consensus bonus
            let consensus_bonus = (cand.sources.len().saturating_sub(1) as f64) * 1.45;

            let c_score = match character {
                "discovery" => {
                    if !cand.is_familiar_artist && !cand.is_heard_track {
                        2.2
                    } else if !cand.is_heard_track {
                        0.4
                    } else {
                        -6.0
                    }
                }
                "familiar" => {
                    if cand.source_kind == "forgotten" {
                        2.6
                    } else if cand.is_familiar_artist {
                        1.8
                    } else {
                        -0.6
                    }
                }
                _ => {
                    if cand.source_kind == "forgotten" {
                        1.0
                    } else if !cand.is_heard_track {
                        0.9
                    } else {
                        -0.5
                    }
                }
            };

            let fatigue_cnt = *recent_artist_counts.get(&cand.track.artist_id).unwrap_or(&0) as f64;
            let fatigue_pen = -(fatigue_cnt * 0.42).min(2.8);

            let session_adj = if session_liked_artists.contains(&cand.track.artist_id) {
                2.0
            } else if session_skipped_artists.contains(&cand.track.artist_id) {
                -4.5
            } else {
                0.0
            };

            let u: f64 = rng.gen_range(0.001..0.999);
            let gumbel = -(-u.ln()).ln() * temp;

            let total = cand.base_score
                + consensus_bonus
                + m_score
                + l_score
                + c_score
                + fatigue_pen
                + session_adj
                + gumbel;
            Scored { cand, score: total }
        })
        .collect();

    scored.sort_by(|a, b| b.score.total_cmp(&a.score));

    let min_artist_gap: usize = 5;
    let max_per_artist: usize = 2;
    let mut chosen: Vec<(Track, String)> = Vec::with_capacity(target_len);
    let mut artist_counts: HashMap<i64, usize> = HashMap::new();
    let mut artist_last_pos: HashMap<i64, usize> = HashMap::new();
    let mut used_idx: HashSet<usize> = HashSet::new();

    for strict_pass in [true, false] {
        if chosen.len() >= target_len {
            break;
        }
        let max_cap = if strict_pass { max_per_artist } else { 4 };
        let gap = if strict_pass { min_artist_gap } else { 2 };

        for _ in 0..target_len {
            if chosen.len() >= target_len {
                break;
            }
            let pos = chosen.len();
            let mut picked_i = None;
            for (i, item) in scored.iter().enumerate() {
                if used_idx.contains(&i) {
                    continue;
                }
                if strict_pass && language != "any" {
                    if language == "instrumental" {
                        let feat = features_map.get(&item.cand.track.id);
                        if !is_instrumental_track(&item.cand.track, feat, instrumental_ids) {
                            continue;
                        }
                    } else {
                        let is_ru = is_russian_track(&item.cand.track, catalog);
                        if (language == "ru" && !is_ru) || (language == "foreign" && is_ru) {
                            continue;
                        }
                    }
                }
                let aid = item.cand.track.artist_id;
                if aid > 0 {
                    let cnt = *artist_counts.get(&aid).unwrap_or(&0);
                    if cnt >= max_cap {
                        continue;
                    }
                    if let Some(&last) = artist_last_pos.get(&aid) {
                        if pos.saturating_sub(last) < gap {
                            continue;
                        }
                    }
                }
                picked_i = Some(i);
                break;
            }
            let Some(i) = picked_i else {
                break;
            };
            used_idx.insert(i);
            let aid = scored[i].cand.track.artist_id;
            if aid > 0 {
                *artist_counts.entry(aid).or_insert(0) += 1;
                artist_last_pos.insert(aid, pos);
            }
            chosen.push((scored[i].cand.track.clone(), scored[i].cand.reason.clone()));
        }
    }

    chosen
}

pub async fn generate_personal_wave(
    catalog: &CatalogService,
    db: &MusicDb,
    profile: &UserProfile,
    params: &WaveParams,
) -> Result<Value> {
    let allow_instrumental = params.language == "instrumental";
    let disliked_tracks: HashSet<&str> =
        profile.disliked_track_ids.iter().map(|s| s.as_str()).collect();
    let disliked_artists: HashSet<i64> = profile.disliked_artist_ids.iter().copied().collect();
    let session_liked: HashSet<i64> = params.session_liked_artists.iter().copied().collect();
    let session_skipped: HashSet<i64> = params.session_skipped_artists.iter().copied().collect();
    let liked_set: HashSet<&str> = profile.liked_track_ids.iter().map(|s| s.as_str()).collect();
    let heard_set: HashSet<&str> = profile.all_heard_track_ids.iter().map(|s| s.as_str()).collect();

    let recently_served = catalog.get_recently_served_wave_ids();
    let mut hard_exclude: HashSet<String> = HashSet::new();
    for id in &params.exclude_ids {
        hard_exclude.insert(id.clone());
    }
    for id in &profile.disliked_track_ids {
        hard_exclude.insert(id.clone());
    }
    for id in &profile.wave_skipped_track_ids {
        hard_exclude.insert(id.clone());
    }
    for id in &recently_served {
        hard_exclude.insert(id.clone());
    }

    let wave_cooldown_set: HashSet<&str> = profile
        .wave_recent_track_ids
        .iter()
        .map(|s| s.as_str())
        .collect();
    let recent_history_set: HashSet<&str> = profile
        .recent_track_ids
        .iter()
        .take(35)
        .map(|s| s.as_str())
        .collect();

    // ALL liked/playlist/taste/followed artists are preserved in profile.seed_artists (no 30 cap)
    let mut base_seeds: Vec<SeedArtist> = profile
        .seed_artists
        .iter()
        .filter(|a| a.id > 0 && !disliked_artists.contains(&a.id))
        .cloned()
        .collect();

    if let Some(ref pl_id) = params.seed_playlist_id {
        if let Some(pl) = db.get_playlists().into_iter().find(|p| p.id == *pl_id) {
            let mut pl_counts: HashMap<i64, (String, i64)> = HashMap::new();
            for t in &pl.tracks {
                if t.artist_id > 0 && !disliked_artists.contains(&t.artist_id) {
                    pl_counts
                        .entry(t.artist_id)
                        .and_modify(|e| {
                            e.1 += 12;
                            if e.0.is_empty() && !t.artist.is_empty() {
                                e.0 = t.artist.clone();
                            }
                        })
                        .or_insert_with(|| (t.artist.clone(), 16));
                }
                for c in &t.contributors {
                    if c.id > 0 && c.id != t.artist_id && !disliked_artists.contains(&c.id) {
                        pl_counts
                            .entry(c.id)
                            .and_modify(|e| {
                                e.1 += 6;
                            })
                            .or_insert_with(|| (c.name.clone(), 8));
                    }
                }
            }
            if !pl_counts.is_empty() {
                let mut pl_seeds: Vec<SeedArtist> = pl_counts
                    .into_iter()
                    .map(|(id, (name, weight))| SeedArtist { id, name, weight })
                    .collect();
                pl_seeds.sort_by(|a, b| b.weight.cmp(&a.weight));
                base_seeds = pl_seeds;
            }
        }
    }

    if let Some(anchor_id) = params.seed_artist_id {
        if !disliked_artists.contains(&anchor_id) {
            let name = base_seeds
                .iter()
                .find(|s| s.id == anchor_id)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            base_seeds.retain(|s| s.id != anchor_id);
            base_seeds.insert(
                0,
                SeedArtist {
                    id: anchor_id,
                    name,
                    weight: 60,
                },
            );
        }
    }

    let is_personalized = !base_seeds.is_empty();
    let seed_id_set: HashSet<i64> = base_seeds.iter().map(|a| a.id).collect();
    let top_seed_set: HashSet<i64> = base_seeds.iter().take(12).map(|a| a.id).collect();

    let sampled_seeds: Vec<SeedArtist> = if is_personalized {
        if let Some(anchor_id) = params.seed_artist_id {
            let mut out = vec![base_seeds[0].clone()];
            if base_seeds.len() > 1 {
                out.extend(weighted_sample_seeds(
                    &base_seeds[1..],
                    3,
                    &profile.wave_recent_artist_counts,
                    &session_liked,
                    &session_skipped,
                ));
            }
            if out[0].name.is_empty() {
                if let Ok(raw) = catalog.fetch_deezer(format!("/artist/{anchor_id}")).await {
                    let a = CatalogService::normalize_deezer_artist_pub(&raw);
                    out[0].name = a.name;
                }
            }
            out
        } else {
            weighted_sample_seeds(
                &base_seeds,
                6,
                &profile.wave_recent_artist_counts,
                &session_liked,
                &session_skipped,
            )
        }
    } else {
        let mut cold: Vec<SeedArtist> = Vec::new();
        if let Ok(val) = catalog.fetch_deezer("/chart/0/artists?limit=25").await {
            if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                let mut parsed: Vec<SeedArtist> = arr
                    .iter()
                    .map(CatalogService::normalize_deezer_artist_pub)
                    .filter(|a| a.id > 0 && !disliked_artists.contains(&a.id))
                    .map(|a| SeedArtist {
                        id: a.id,
                        name: a.name,
                        weight: 5,
                    })
                    .collect();
                parsed.shuffle(&mut rand::thread_rng());
                cold.extend(parsed.into_iter().take(6));
            }
        }
        cold
    };

    let src = &params.sources;

    // --- Parallel Stage 1: Modular Multi-Source Hybrid Ensemble ---
    let radio_seeds: Vec<SeedArtist> = if src.deezer {
        sampled_seeds.iter().take(4).cloned().collect()
    } else {
        vec![]
    };
    let deezer_graph_seeds: Vec<SeedArtist> = if src.deezer {
        sampled_seeds.iter().take(6).cloned().collect()
    } else {
        vec![]
    };
    let ytmusic_seeds: Vec<SeedArtist> = if src.ytmusic {
        sampled_seeds.iter().take(2).cloned().collect()
    } else {
        vec![]
    };
    let playlist_seeds: Vec<SeedArtist> = if src.playlists {
        sampled_seeds.iter().take(2).cloned().collect()
    } else {
        vec![]
    };
    let musicmap_seeds: Vec<SeedArtist> = if src.musicmap {
        sampled_seeds.iter().take(2).cloned().collect()
    } else {
        vec![]
    };
    let top_seeds: Vec<SeedArtist> = if params.character == "discovery" {
        vec![]
    } else {
        sampled_seeds.iter().take(4).cloned().collect()
    };
    let instrumental_seeds: Vec<SeedArtist> = if allow_instrumental {
        sampled_seeds.iter().take(3).cloned().collect()
    } else {
        vec![]
    };

    let (
        radio_results,
        deezer_graph_results,
        ytmusic_results,
        playlist_results,
        musicmap_results,
        seed_top_results,
        instrumental_results,
    ) = tokio::join!(
        futures_util::future::join_all(radio_seeds.iter().map(|s| async move {
            let list = catalog
                .fetch_deezer(format!("/artist/{}/radio?limit=40", s.id))
                .await
                .ok()
                .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
                .unwrap_or_default();
            (s.clone(), list)
        })),
        futures_util::future::join_all(deezer_graph_seeds.iter().map(|s| async move {
            let nbrs = fetch_deezer_neighbors(catalog, db, s.id).await;
            (s.clone(), nbrs)
        })),
        futures_util::future::join_all(ytmusic_seeds.iter().map(|s| async move {
            let (nbrs, tracks) = fetch_ytmusic_signals(catalog, db, s, allow_instrumental).await;
            (s.clone(), nbrs, tracks)
        })),
        futures_util::future::join_all(playlist_seeds.iter().map(|s| async move {
            let (nbrs, tracks) =
                fetch_playlist_cooccurrence(catalog, db, s, allow_instrumental).await;
            (s.clone(), nbrs, tracks)
        })),
        futures_util::future::join_all(musicmap_seeds.iter().map(|s| async move {
            let nbrs = fetch_musicmap_neighbors(catalog, db, s).await;
            (s.clone(), nbrs)
        })),
        futures_util::future::join_all(top_seeds.iter().map(|s| async move {
            let list = catalog.fetch_artist_top_tracks(s.id, 30).await;
            (s.clone(), list)
        })),
        futures_util::future::join_all(instrumental_seeds.iter().map(|s| async move {
            let q = if s.name.trim().is_empty() {
                "instrumental chill ambient".to_string()
            } else {
                format!("{} instrumental", s.name.trim())
            };
            let list = catalog
                .fetch_deezer(format!("/search/track?q={}&limit=14", urlencoding::encode(&q)))
                .await
                .ok()
                .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
                .unwrap_or_default();
            (s.clone(), list)
        }))
    );

    // Build multi-source collaborative overlap map for 1-hop neighbors
    struct NeighborAgg {
        artist_id: i64,
        name: String,
        overlap: usize,
        weight_sum: f64,
        sources: HashSet<&'static str>,
        via_seed_name: String,
    }
    let mut neighbor_map: HashMap<i64, NeighborAgg> = HashMap::new();
    let mut absorb_neighbors = |seed_name: &str, src_tag: &'static str, nbrs: &[GraphNeighbor]| {
        for n in nbrs {
            if n.artist_id <= 0
                || disliked_artists.contains(&n.artist_id)
                || session_skipped.contains(&n.artist_id)
            {
                continue;
            }
            neighbor_map
                .entry(n.artist_id)
                .and_modify(|e| {
                    e.overlap += 1;
                    e.weight_sum += n.weight;
                    e.sources.insert(src_tag);
                })
                .or_insert_with(|| {
                    let mut set = HashSet::new();
                    set.insert(src_tag);
                    NeighborAgg {
                        artist_id: n.artist_id,
                        name: n.name.clone(),
                        overlap: 1,
                        weight_sum: n.weight,
                        sources: set,
                        via_seed_name: seed_name.to_string(),
                    }
                });
        }
    };

    for (seed, nbrs) in &deezer_graph_results {
        absorb_neighbors(&seed.name, "deezer", nbrs);
    }
    for (seed, nbrs, _) in &ytmusic_results {
        absorb_neighbors(&seed.name, "ytmusic", nbrs);
    }
    for (seed, nbrs, _) in &playlist_results {
        absorb_neighbors(&seed.name, "playlists", nbrs);
    }
    for (seed, nbrs) in &musicmap_results {
        absorb_neighbors(&seed.name, "musicmap", nbrs);
    }

    // Rank 1-hop neighbors by multi-source consensus + collaborative overlap + freshness + precomputed jitter
    let mut ranked_neighbors: Vec<(NeighborAgg, f64)> = {
        let mut rng = rand::thread_rng();
        neighbor_map
            .into_values()
            .filter(|n| {
                if params.character == "discovery" {
                    !seed_id_set.contains(&n.artist_id)
                } else {
                    !top_seed_set.contains(&n.artist_id)
                }
            })
            .map(|n| {
                let f = *profile
                    .wave_recent_artist_counts
                    .get(&n.artist_id)
                    .unwrap_or(&0) as f64;
                let multi_source_bonus = (n.sources.len().saturating_sub(1) as f64) * 1.85;
                let score = (n.overlap as f64 * 2.1 + n.weight_sum + multi_source_bonus)
                    / (1.0 + 0.5 * f)
                    + rng.gen_range(0.0..1.4);
                (n, score)
            })
            .collect()
    };
    ranked_neighbors.sort_by(|a, b| b.1.total_cmp(&a.1));
    let ranked_neighbors: Vec<NeighborAgg> = ranked_neighbors.into_iter().map(|(n, _)| n).collect();

    // --- Parallel Stage 2: Neighbor Top Tracks + 2-hop Expansion ---
    let neighbor_pick_count = match params.character.as_str() {
        "discovery" => 7,
        "familiar" => 3,
        _ => 5,
    };
    let chosen_neighbors: Vec<(i64, String, usize, HashSet<&'static str>, String)> = ranked_neighbors
        .iter()
        .take(neighbor_pick_count)
        .map(|n| {
            (
                n.artist_id,
                n.name.clone(),
                n.overlap,
                n.sources.clone(),
                n.via_seed_name.clone(),
            )
        })
        .collect();

    let two_hop_anchors: Vec<(i64, String)> = if params.character != "familiar" && src.deezer {
        ranked_neighbors
            .iter()
            .take(2)
            .map(|n| (n.artist_id, n.name.clone()))
            .collect()
    } else {
        vec![]
    };

    let (neighbor_tops, two_hop_graphs) = tokio::join!(
        futures_util::future::join_all(chosen_neighbors.iter().map(
            |(aid, aname, overlap, srcs, via)| async move {
                let list = catalog.fetch_artist_top_tracks(*aid, 20).await;
                (*aid, aname.clone(), *overlap, srcs.clone(), via.clone(), list)
            }
        )),
        futures_util::future::join_all(two_hop_anchors.iter().map(|(aid, aname)| async move {
            let nbrs = fetch_deezer_neighbors(catalog, db, *aid).await;
            (aname.clone(), nbrs)
        }))
    );

    let mut hop2_pick: Vec<(i64, String)> = Vec::new();
    let chosen_1hop_set: HashSet<i64> = chosen_neighbors.iter().map(|(id, ..)| *id).collect();
    for (via_name, nbrs) in two_hop_graphs {
        let mut shuffled = nbrs;
        shuffled.shuffle(&mut rand::thread_rng());
        for n in shuffled {
            if n.artist_id > 0
                && !seed_id_set.contains(&n.artist_id)
                && !chosen_1hop_set.contains(&n.artist_id)
                && !disliked_artists.contains(&n.artist_id)
                && !hop2_pick.iter().any(|(id, _)| *id == n.artist_id)
            {
                hop2_pick.push((n.artist_id, via_name.clone()));
                if hop2_pick.len() >= 3 {
                    break;
                }
            }
        }
        if hop2_pick.len() >= 3 {
            break;
        }
    }

    let hop2_tops = futures_util::future::join_all(hop2_pick.into_iter().map(
        |(aid, via_name)| async move {
            let list = catalog.fetch_artist_top_tracks(aid, 12).await;
            (via_name, list)
        },
    ))
    .await;

    // --- Assemble Candidate Pool with Multi-Source Consensus Merging ---
    let mut raw_candidates: Vec<Candidate> = Vec::new();
    let mut idx_by_id: HashMap<String, usize> = HashMap::new();
    let mut idx_by_isrc: HashMap<String, usize> = HashMap::new();
    let mut idx_by_sig: HashMap<String, usize> = HashMap::new();

    {
        let mut push_candidate = |track: Track,
                                  base_score: f64,
                                  source_kind: &'static str,
                                  source_tags: &[&'static str],
                                  reason: String,
                                  allow_wave_cooldown: bool| {
            if track.id.is_empty() || track.title.trim().is_empty() {
                return;
            }
            if track.duration_sec > 0.0 && (track.duration_sec < 45.0 || track.duration_sec > 900.0)
            {
                return;
            }
            if is_noise_track(&track.title, allow_instrumental) {
                return;
            }
            if hard_exclude.contains(&track.id)
                || disliked_tracks.contains(track.id.as_str())
                || disliked_artists.contains(&track.artist_id)
            {
                return;
            }
            if !allow_wave_cooldown
                && (wave_cooldown_set.contains(track.id.as_str())
                    || recent_history_set.contains(track.id.as_str()))
            {
                return;
            }
            let is_heard =
                heard_set.contains(track.id.as_str()) || liked_set.contains(track.id.as_str());
            if params.character == "discovery"
                && (is_heard || top_seed_set.contains(&track.artist_id))
            {
                return;
            }

            let sig = format!("{}|{}", artist_key(&track.artist), norm_title(&track.title));
            let existing_idx = idx_by_id
                .get(&track.id)
                .copied()
                .or_else(|| {
                    if !track.isrc.is_empty() {
                        idx_by_isrc.get(&track.isrc).copied()
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    if sig.len() > 2 {
                        idx_by_sig.get(&sig).copied()
                    } else {
                        None
                    }
                });

            if let Some(ex_i) = existing_idx {
                let ex = &mut raw_candidates[ex_i];
                for &st in source_tags {
                    ex.sources.insert(st);
                }
                if base_score > ex.base_score {
                    ex.base_score = base_score;
                }
                if ex.sources.len() >= 2 {
                    ex.reason = "Рекомендовано сразу несколькими источниками".into();
                }
                return;
            }

            let new_idx = raw_candidates.len();
            idx_by_id.insert(track.id.clone(), new_idx);
            if !track.isrc.is_empty() {
                idx_by_isrc.insert(track.isrc.clone(), new_idx);
            }
            if sig.len() > 2 {
                idx_by_sig.insert(sig, new_idx);
            }

            let mut sources = HashSet::new();
            for &st in source_tags {
                sources.insert(st);
            }
            let is_familiar_artist = seed_id_set.contains(&track.artist_id);
            raw_candidates.push(Candidate {
                track,
                base_score,
                source_kind,
                sources,
                reason,
                is_familiar_artist,
                is_heard_track: is_heard,
            });
        };

        // 1. Forgotten favorites
        if params.character != "discovery" {
            let mut forgotten = profile.forgotten_favorites.clone();
            forgotten.shuffle(&mut rand::thread_rng());
            for t in forgotten.into_iter().take(12) {
                push_candidate(t, 2.9, "forgotten", &["library"], "Давно не слушали".into(), false);
            }
        }

        // 2. Deezer Artist Radio
        for (seed, list) in radio_results {
            let reason = if seed.name.is_empty() {
                "В стиле вашего вкуса".to_string()
            } else {
                format!("Похоже на {}", seed.name)
            };
            let mut tracks: Vec<Track> = list
                .iter()
                .map(|r| catalog.normalize_deezer_track(r))
                .collect();
            tracks.shuffle(&mut rand::thread_rng());
            for t in tracks.into_iter().take(18) {
                let bonus = if t.artist_id == seed.id { 2.0 } else { 2.5 };
                push_candidate(t, bonus, "radio", &["deezer"], reason.clone(), false);
            }
        }

        // 3. YouTube Music Neural Radio (`RDAMVM`) mapped to clean Deezer catalog
        for (seed, _, tracks) in ytmusic_results {
            let reason = if seed.name.is_empty() {
                "Нейромикс YouTube Music".to_string()
            } else {
                format!("Микс по {}", seed.name)
            };
            let mut list = tracks;
            list.shuffle(&mut rand::thread_rng());
            for t in list.into_iter().take(10) {
                push_candidate(t, 2.75, "ytmusic_radio", &["ytmusic"], reason.clone(), false);
            }
        }

        // 4. Deezer User Playlist Co-occurrence tracks
        for (seed, _, tracks) in playlist_results {
            let reason = if seed.name.is_empty() {
                "Из плейлистов слушателей".to_string()
            } else {
                format!("В плейлистах с {}", seed.name)
            };
            let mut list = tracks;
            list.shuffle(&mut rand::thread_rng());
            for t in list.into_iter().take(12) {
                push_candidate(
                    t,
                    2.55,
                    "playlist_cooc",
                    &["playlists"],
                    reason.clone(),
                    false,
                );
            }
        }

        // 5. 1-hop Multi-Source Neighbors
        for (_aid, _aname, overlap, srcs, via_seed, list) in neighbor_tops {
            let src_vec: Vec<&'static str> = srcs.into_iter().collect();
            let reason = if src_vec.len() >= 2 {
                "Совпадение по нескольким источникам".to_string()
            } else if overlap >= 2 {
                "Совпадает сразу с несколькими вашими артистами".to_string()
            } else if !via_seed.is_empty() {
                format!("Рядом с {via_seed}")
            } else {
                "Новое открытие для вас".to_string()
            };
            let mut tracks: Vec<Track> = list
                .iter()
                .map(|r| catalog.normalize_deezer_track(r))
                .collect();
            tracks.shuffle(&mut rand::thread_rng());
            let overlap_boost = (overlap as f64).min(4.0) * 0.65;
            for t in tracks.into_iter().take(8) {
                push_candidate(
                    t,
                    2.2 + overlap_boost,
                    "related_1hop",
                    &src_vec,
                    reason.clone(),
                    false,
                );
            }
        }

        // 6. 2-hop Discovery Neighbors
        for (via_name, list) in hop2_tops {
            let reason = if via_name.is_empty() {
                "Свежее открытие".to_string()
            } else {
                format!("Открытие через {via_name}")
            };
            let mut tracks: Vec<Track> = list
                .iter()
                .map(|r| catalog.normalize_deezer_track(r))
                .collect();
            tracks.shuffle(&mut rand::thread_rng());
            for t in tracks.into_iter().take(6) {
                push_candidate(t, 2.0, "related_2hop", &["deezer"], reason.clone(), false);
            }
        }

        // 7. Deep Cuts from sampled seed artists
        for (seed, list) in seed_top_results {
            let reason = if seed.name.is_empty() {
                "Из ваших любимых артистов".to_string()
            } else {
                format!("От {}", seed.name)
            };
            let mut tracks: Vec<(usize, Track)> = list
                .iter()
                .enumerate()
                .map(|(idx, r)| (idx, catalog.normalize_deezer_track(r)))
                .collect();
            tracks.shuffle(&mut rand::thread_rng());
            for (idx, t) in tracks.into_iter().take(8) {
                let deep_bonus = if idx >= 4 { 2.35 } else { 1.75 };
                push_candidate(t, deep_bonus, "deep_cut", &["deezer"], reason.clone(), false);
            }
        }

        // 8. Instrumental enrichment when "Без слов" is active
        for (seed, list) in instrumental_results {
            let reason = if seed.name.is_empty() {
                "Инструментальная подборка".to_string()
            } else {
                format!("Инструментал · {}", seed.name)
            };
            let mut tracks: Vec<Track> = list
                .iter()
                .map(|r| catalog.normalize_deezer_track(r))
                .collect();
            tracks.shuffle(&mut rand::thread_rng());
            for t in tracks.into_iter().take(10) {
                push_candidate(t, 2.8, "instrumental", &["deezer"], reason.clone(), false);
            }
        }
    }

    if raw_candidates.len() < 12 {
        let fallback_ep = if allow_instrumental {
            "/search/track?q=instrumental%20ambient%20lofi&limit=40"
        } else {
            "/chart/0/tracks?limit=40"
        };
        if let Ok(val) = catalog.fetch_deezer(fallback_ep).await {
            if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                let mut fallback_tracks: Vec<Track> = arr
                    .iter()
                    .map(|r| catalog.normalize_deezer_track(r))
                    .collect();
                fallback_tracks.shuffle(&mut rand::thread_rng());
                for t in fallback_tracks {
                    if t.id.is_empty()
                        || is_noise_track(&t.title, allow_instrumental)
                        || hard_exclude.contains(&t.id)
                        || disliked_tracks.contains(t.id.as_str())
                        || disliked_artists.contains(&t.artist_id)
                        || idx_by_id.contains_key(&t.id)
                    {
                        continue;
                    }
                    let is_heard =
                        heard_set.contains(t.id.as_str()) || liked_set.contains(t.id.as_str());
                    if params.character == "discovery" && is_heard {
                        continue;
                    }
                    idx_by_id.insert(t.id.clone(), raw_candidates.len());
                    let mut sources = HashSet::new();
                    sources.insert("deezer");
                    raw_candidates.push(Candidate {
                        track: t,
                        base_score: 0.9,
                        source_kind: "cold_start",
                        sources,
                        reason: if allow_instrumental {
                            "Инструментальная музыка".into()
                        } else {
                            "Новое в потоке".into()
                        },
                        is_familiar_artist: false,
                        is_heard_track: is_heard,
                    });
                    if raw_candidates.len() >= 28 {
                        break;
                    }
                }
            }
        }
    }

    // --- Stage 3: Audio Feature Enrichment (BPM / Gain from Deezer) when mood != "any" ---
    let candidate_ids: Vec<String> = raw_candidates.iter().map(|c| c.track.id.clone()).collect();
    let instrumental_ids = if allow_instrumental {
        db.get_instrumental_track_ids(&candidate_ids)
    } else {
        HashSet::new()
    };

    let mut features_map: HashMap<String, TrackFeatures> = HashMap::new();
    if params.mood != "any" && !raw_candidates.is_empty() {
        features_map = db.get_track_features_batch(&candidate_ids);

        let to_enrich: Vec<Track> = raw_candidates
            .iter()
            .filter(|c| c.track.deezer_id > 0 && !features_map.contains_key(&c.track.id))
            .take(24)
            .map(|c| c.track.clone())
            .collect();

        if !to_enrich.is_empty() {
            let enriched = futures_util::future::join_all(to_enrich.into_iter().map(|t| async move {
                let raw = catalog
                    .fetch_deezer(format!("/track/{}", t.deezer_id))
                    .await
                    .ok()?;
                let bpm = raw.get("bpm").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let gain = raw.get("gain").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let rank = raw.get("rank").and_then(|v| v.as_i64()).unwrap_or(0);
                let release_year = raw
                    .get("release_date")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.get(0..4))
                    .and_then(|y| y.parse::<i64>().ok())
                    .unwrap_or(0);
                Some(TrackFeatures {
                    track_id: t.id,
                    bpm,
                    gain,
                    release_year,
                    rank,
                    tags: vec![],
                })
            }))
            .await;

            for feat in enriched.into_iter().flatten() {
                db.save_track_features(&feat);
                features_map.insert(feat.track_id.clone(), feat);
            }
        }
    }

    // --- Stage 4: Diverse Stochastic Selection ---
    let selected = select_diverse_wave(
        raw_candidates,
        24,
        &params.character,
        &params.mood,
        &params.language,
        &features_map,
        &instrumental_ids,
        &profile.wave_recent_artist_counts,
        &session_liked,
        &session_skipped,
        catalog,
    );

    let served_ids: Vec<String> = selected.iter().map(|(t, _)| t.id.clone()).collect();
    catalog.remember_served_wave_ids(&served_ids);

    let tracks_json: Vec<Value> = selected
        .into_iter()
        .map(|(t, reason)| {
            let mut v = serde_json::to_value(&t).unwrap_or_else(|_| json!({}));
            if let Some(obj) = v.as_object_mut() {
                obj.insert("wave_reason".to_string(), json!(reason));
            }
            v
        })
        .collect();

    let basis_artists: Vec<String> = sampled_seeds
        .iter()
        .filter(|s| !s.name.is_empty())
        .take(4)
        .map(|s| s.name.clone())
        .collect();

    Ok(json!({
        "session_id": params.session_id,
        "character": params.character,
        "mood": params.mood,
        "language": params.language,
        "sources": params.sources.active_names(),
        "personalized": is_personalized,
        "basis_artists": basis_artists,
        "tracks": tracks_json,
    }))
}

/// Suggest popular + personalized artists for the Settings Favorite Artists picker (Yandex Music primary).
pub async fn get_artist_suggestions(
    catalog: &CatalogService,
    profile: &UserProfile,
    index: usize,
) -> Result<Value> {
    let mut out: Vec<CatalogArtist> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    let mut seen_names: HashSet<String> = HashSet::new();

    fn push_unique(
        out: &mut Vec<CatalogArtist>,
        seen: &mut HashSet<i64>,
        seen_names: &mut HashSet<String>,
        a: CatalogArtist,
    ) {
        let name_key = artist_key(&a.name);
        if a.id > 0
            && !name_key.is_empty()
            && !a.picture_url.is_empty()
            && seen.insert(a.id)
            && seen_names.insert(name_key)
        {
            out.push(a);
        }
    }

    if let Ok(chart) = catalog.fetch_yandex("/landing3/chart").await {
        if let Some(arr) = chart
            .pointer("/result/chart/tracks")
            .and_then(|v| v.as_array())
        {
            for item in arr.iter().skip(index) {
                let raw_t = item.get("track").unwrap_or(item);
                if let Some(a_arr) = raw_t.get("artists").and_then(|v| v.as_array()) {
                    for ra in a_arr {
                        push_unique(
                            &mut out,
                            &mut seen,
                            &mut seen_names,
                            catalog.normalize_yandex_artist(ra),
                        );
                        if out.len() >= 30 {
                            break;
                        }
                    }
                }
                if out.len() >= 30 {
                    break;
                }
            }
        }
    }

    if index == 0 {
        let seed_names: Vec<String> = profile
            .seed_artists
            .iter()
            .filter(|a| !a.name.trim().is_empty())
            .take(4)
            .map(|a| a.name.clone())
            .collect();
        let ym_res = futures_util::future::join_all(
            seed_names.iter().map(|n| catalog.resolve_ym_artist_id(n)),
        )
        .await;
        let ym_ids: Vec<i64> = ym_res.into_iter().flatten().map(|(id, _, _)| id).collect();
        let briefs = futures_util::future::join_all(
            ym_ids
                .iter()
                .map(|id| catalog.fetch_yandex(format!("/artists/{id}/brief-info"))),
        )
        .await;
        let mut personal: Vec<CatalogArtist> = Vec::new();
        for b in briefs.into_iter().flatten() {
            if let Some(a) = b.pointer("/result/artist") {
                personal.push(catalog.normalize_yandex_artist(a));
            }
            if let Some(arr) = b.pointer("/result/similarArtists").and_then(|v| v.as_array()) {
                for r in arr.iter().take(6) {
                    personal.push(catalog.normalize_yandex_artist(r));
                }
            }
        }
        // Put personalized suggestions before general chart artists
        if !personal.is_empty() {
            let chart_tail = std::mem::take(&mut out);
            seen.clear();
            seen_names.clear();
            for a in personal.into_iter().chain(chart_tail) {
                push_unique(&mut out, &mut seen, &mut seen_names, a);
                if out.len() >= 30 {
                    break;
                }
            }
        }
    }

    if out.len() < 12 {
        let val = catalog
            .fetch_deezer(format!("/chart/0/artists?limit=24&index={index}"))
            .await
            .unwrap_or_else(|_| json!({ "data": [] }));
        if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
            for raw in arr {
                push_unique(
                    &mut out,
                    &mut seen,
                    &mut seen_names,
                    CatalogService::normalize_deezer_artist_pub(raw),
                );
            }
        }
    }

    let next_index = if out.len() >= 18 && index < 75 {
        Some(index + 24)
    } else {
        None
    };
    out.truncate(30);
    Ok(json!({ "artists": out, "next_index": next_index }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_track(id: &str, artist_id: i64, artist: &str, title: &str) -> Track {
        Track {
            id: id.into(),
            source: "deezer".into(),
            deezer_id: id.trim_start_matches("dz:").parse().unwrap_or(0),
            title: title.into(),
            artist: artist.into(),
            artist_id,
            duration_sec: 210.0,
            ..Default::default()
        }
    }

    #[test]
    fn test_calm_sad_work_energetic_moods() {
        let slow = mk_track("dz:1", 10, "Artist", "Дождь и грусть (Acoustic)");
        let fast = mk_track("dz:2", 10, "Artist", "Upbeat Club Remix");
        let work_trk = mk_track("dz:3", 11, "Artist", "Deep Synth Study Flow");
        let slow_f = TrackFeatures {
            track_id: "dz:1".into(),
            bpm: 72.0,
            gain: -6.2,
            release_year: 2020,
            rank: 500_000,
            tags: vec!["ballad".into(), "sad".into(), "chill".into()],
        };
        let fast_f = TrackFeatures {
            track_id: "dz:2".into(),
            bpm: 142.0,
            gain: -12.1,
            release_year: 2020,
            rank: 500_000,
            tags: vec!["dance".into(), "energetic".into()],
        };
        let work_f = TrackFeatures {
            track_id: "dz:3".into(),
            bpm: 108.0,
            gain: -8.0,
            release_year: 2022,
            rank: 300_000,
            tags: vec!["focus".into(), "synthwave".into()],
        };
        assert!(score_mood(&slow, Some(&slow_f), "calm") > score_mood(&fast, Some(&fast_f), "calm") + 4.0);
        assert!(score_mood(&slow, Some(&slow_f), "sad") > score_mood(&fast, Some(&fast_f), "sad") + 5.0);
        assert!(score_mood(&fast, Some(&fast_f), "energetic") > score_mood(&slow, Some(&slow_f), "energetic") + 4.0);
        assert!(score_mood(&work_trk, Some(&work_f), "work") > score_mood(&fast, Some(&fast_f), "work") + 3.0);
    }

    #[test]
    fn test_instrumental_language_scoring() {
        let client = reqwest::Client::new();
        let catalog = CatalogService::new(client);
        let inst = mk_track("dz:10", 1, "Artist", "Midnight Rain (Instrumental)");
        let vocal = mk_track("dz:11", 2, "Artist", "Summer Pop Hit");
        let ids = HashSet::new();
        assert!(
            score_language(&inst, "instrumental", None, &ids, &catalog)
                > score_language(&vocal, "instrumental", None, &ids, &catalog) + 5.0
        );
    }

    #[test]
    fn test_musicmap_html_and_ytmusic_extractors() {
        let html = r#"<a href="radiohead" class="S" id="s0">Radiohead</a><a href="thom+yorke" class="S" id="s1">Thom Yorke</a><a href="muse" class="S" id="s2">Muse &amp; Co</a>"#;
        let parsed = parse_musicmap_html(html, "Radiohead");
        assert_eq!(parsed, vec!["Thom Yorke", "Muse & Co"]);

        let yt_next = json!({
            "contents": {
                "playlistPanelVideoRenderer": {
                    "title": { "runs": [{ "text": "Nude" }] },
                    "shortBylineText": { "runs": [{ "text": "Radiohead" }] }
                }
            }
        });
        let tracks = extract_ytmusic_radio_tracks(&yt_next);
        assert_eq!(tracks, vec![("Nude".into(), "Radiohead".into())]);
    }

    #[test]
    fn test_wave_sources_parsing_and_fallback() {
        let s = WaveSources::from_query_or_pref(Some("ytmusic,playlists"), None);
        assert!(!s.deezer && s.ytmusic && s.playlists && !s.musicmap);
        let fallback = WaveSources::from_query_or_pref(Some("none"), None);
        assert!(fallback.deezer);
    }

    #[test]
    fn test_diverse_wave_enforces_artist_spacing_and_cap() {
        let client = reqwest::Client::new();
        let catalog = CatalogService::new(client);
        let mut cands = Vec::new();
        let mut src = HashSet::new();
        src.insert("deezer");
        for i in 1..=8 {
            cands.push(Candidate {
                track: mk_track(&format!("dz:10{i}"), 1, "Artist One", &format!("Song {i}")),
                base_score: 5.0,
                source_kind: "radio",
                sources: src.clone(),
                reason: "Test".into(),
                is_familiar_artist: true,
                is_heard_track: false,
            });
        }
        for aid in 2..=20 {
            cands.push(Candidate {
                track: mk_track(&format!("dz:20{aid}"), aid, &format!("Artist {aid}"), "Track A"),
                base_score: 3.0,
                source_kind: "related_1hop",
                sources: src.clone(),
                reason: "Test".into(),
                is_familiar_artist: false,
                is_heard_track: false,
            });
        }
        let chosen = select_diverse_wave(
            cands,
            16,
            "balance",
            "any",
            "any",
            &HashMap::new(),
            &HashSet::new(),
            &HashMap::new(),
            &HashSet::new(),
            &HashSet::new(),
            &catalog,
        );
        assert_eq!(chosen.len(), 16);
        let a1_positions: Vec<usize> = chosen
            .iter()
            .enumerate()
            .filter(|(_, (t, _))| t.artist_id == 1)
            .map(|(i, _)| i)
            .collect();
        assert!(a1_positions.len() <= 2, "Artist 1 appeared too often: {:?}", a1_positions);
        if a1_positions.len() == 2 {
            assert!(
                a1_positions[1] - a1_positions[0] >= 5,
                "Artist 1 tracks too close: {:?}",
                a1_positions
            );
        }
    }

    #[test]
    fn test_legacy_wave_params_mapping() {
        let mut q = HashMap::new();
        q.insert("mood".into(), "chill".into());
        let p = WaveParams::from_query(&q, None);
        assert_eq!(p.character, "balance");
        assert_eq!(p.mood, "calm");

        let mut q2 = HashMap::new();
        q2.insert("mood".into(), "sad".into());
        q2.insert("language".into(), "instrumental".into());
        let p2 = WaveParams::from_query(&q2, None);
        assert_eq!(p2.mood, "sad");
        assert_eq!(p2.language, "instrumental");
    }

    #[test]
    fn test_neighbor_ranking_precomputed_jitter_never_panics() {
        let mut rng = rand::thread_rng();
        let mut items: Vec<(i64, f64)> = (1..=100)
            .map(|id| (id, (id % 5) as f64 * 2.2 + rng.gen_range(0.0..1.4)))
            .collect();
        items.sort_by(|a, b| b.1.total_cmp(&a.1));
        assert_eq!(items.len(), 100);
        for w in items.windows(2) {
            assert!(w[0].1 >= w[1].1);
        }
    }
}
