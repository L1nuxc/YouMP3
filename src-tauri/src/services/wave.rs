use crate::db::MusicDb;
use crate::models::{GraphNeighbor, SeedArtist, Track, TrackFeatures, UserProfile};
use crate::services::catalog::{
    decode_ym_id, encode_ym_id, is_foreign_genre, is_ru_genre, CatalogArtist, CatalogService,
};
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
const CURATED_PL_CACHE_TTL_MS: i64 = 24 * 60 * 60 * 1000; // 24 hours
const MIN_DEEZER_FANS: i64 = 1500;

const YTMUSIC_SEARCH_URL: &str = "https://music.youtube.com/youtubei/v1/search?prettyPrint=false";
const YTMUSIC_NEXT_URL: &str = "https://music.youtube.com/youtubei/v1/next?prettyPrint=false";
const YTMUSIC_BROWSE_URL: &str = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";

static MUSICMAP_LINK_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)<a[^>]*class=["']S["'][^>]*>([^<]+)</a>"#).unwrap());

/// Whole-word / delimiter-bounded instrumental detection regex.
/// Fixes substring false positives like "ost" in "lost"/"ghost"/"almost"/"most"/"post"/"cost".
static INSTRUMENTAL_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?i)(?:^|[\s(\[\-–—/.,:;])(?:instrumental|инструментал|без\s+слов|piano\s+version|piano\s+solo|guitar\s+solo|acoustic\s+instrumental|original\s+score|soundtrack|ost|nocturne|etude|prelude|overture|sonata|concerto|symphony|interlude|ambient|lo-?fi|chillhop|synthwave|retrowave|post-?rock|orchestral|neoclassical|classical|minimalism)(?:$|[\s)\]\-–—/.,:;])"#,
    )
    .unwrap()
});

static EXPLICIT_INST_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?i)(?:^|[\s(\[\-–—/.,:;])(?:instrumental|инструментал|без\s+слов)(?:$|[\s)\]\-–—/.,:;])"#)
        .unwrap()
});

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
    "lullaby",
    "nursery rhyme",
    "колыбельн",
    "originally performed",
    "made famous by",
    "cover version",
    "backing track",
    "minus one",
    "минусовка",
    "type beat",
    "prod by",
    "prodby",
    "white noise",
    "белый шум",
    "rain sounds",
    "звуки дождя",
    "asmr",
    "асмр",
    "meditation timer",
    "аудиокнига",
    "audiobook",
    "подкаст",
    "podcast",
    "(live)",
    "[live]",
    "live at",
    "live in",
    "live session",
    "live version",
    "improv",
    "ambient effects",
    "relaxation",
    "massage",
    "пианино для",
    "для тишины",
];

const NON_MUSIC_GENRES: &[&str] = &[
    "fairytales",
    "children",
    "audiobooks",
    "podcasts",
    "humor",
    "poetry",
    "spoken",
    "asmr",
    "forchildren",
    "education",
    "news",
    "books",
];

const INSTRUMENTAL_GENRES: &[&str] = &[
    "classical",
    "classicalmasterpieces",
    "modernclassical",
    "neoclassical",
    "ambient",
    "lofi",
    "relax",
    "soundtrack",
    "films",
    "videogame",
    "newage",
    "postrock",
    "instrumental",
    "jazz",
    "smoothjazz",
    "chillout",
    "lounge",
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
    "спокойн",
    "тишин",
    "колыбель",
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
    "heartbreak",
    "alone",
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
    "разбит",
    "потерял",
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
    "interlude",
    "synth",
    "deep",
    "coding",
];

// --- Yandex & Deezer Genre Tables ---
const CALM_GENRES: &[&str] = &[
    "ambient",
    "chillout",
    "lounge",
    "acoustic",
    "folk",
    "rusfolk",
    "bard",
    "rusbards",
    "indie",
    "rusindie",
    "dreampop",
    "lofi",
    "soul",
    "russoul",
    "rnb",
    "jazz",
    "smoothjazz",
    "classical",
    "classicalmasterpieces",
    "modernclassical",
    "neoclassical",
    "newage",
    "relax",
    "downtempo",
    "triphop",
    "singer",
    "ballad",
];

const CALM_VETO_GENRES: &[&str] = &[
    "metal",
    "rusmetal",
    "hardrock",
    "punk",
    "ruspunk",
    "phonk",
    "dnb",
    "drumandbass",
    "dubstep",
    "techno",
    "hardcore",
    "hyperpop",
    "trance",
    "club",
];

const SAD_GENRES: &[&str] = &[
    "indie",
    "rusindie",
    "postpunk",
    "shoegaze",
    "emo",
    "alternative",
    "rusalternative",
    "ballad",
    "acoustic",
    "folk",
    "rusfolk",
    "bard",
    "rusbards",
    "blues",
    "soul",
    "russoul",
    "dreampop",
    "sad",
    "darkwave",
    "slowcore",
    "melancholic",
];

const SAD_VETO_GENRES: &[&str] = &[
    "dance",
    "club",
    "disco",
    "party",
    "phonk",
    "dnb",
    "drumandbass",
    "dubstep",
    "edm",
    "hyperpop",
    "kpop",
    "house",
    "techno",
];

const ENERGETIC_GENRES: &[&str] = &[
    "dance",
    "house",
    "techno",
    "dnb",
    "drumandbass",
    "edm",
    "electro",
    "electronic",
    "trance",
    "dubstep",
    "phonk",
    "hyperpop",
    "punk",
    "ruspunk",
    "metal",
    "rusmetal",
    "hardrock",
    "rock",
    "rusrock",
    "rap",
    "rusrap",
    "foreignrap",
    "hiphop",
    "trap",
    "pop",
    "ruspop",
    "club",
    "disco",
    "funk",
    "synthwave",
    "party",
    "workout",
    "hype",
];

const ENERGETIC_VETO_GENRES: &[&str] = &[
    "ambient",
    "classical",
    "classicalmasterpieces",
    "modernclassical",
    "neoclassical",
    "lofi",
    "relax",
    "newage",
    "lullaby",
    "bard",
    "rusbards",
    "smoothjazz",
    "acoustic",
    "sleep",
];

const FOCUS_GENRES: &[&str] = &[
    "ambient",
    "lofi",
    "electronic",
    "downtempo",
    "minimal",
    "synthwave",
    "postrock",
    "classical",
    "classicalmasterpieces",
    "modernclassical",
    "neoclassical",
    "jazz",
    "smoothjazz",
    "instrumental",
    "chillout",
    "lounge",
    "triphop",
    "soundtrack",
    "deephouse",
    "idm",
    "relax",
    "films",
    "videogame",
];

const FOCUS_VETO_GENRES: &[&str] = &[
    "metal",
    "rusmetal",
    "punk",
    "ruspunk",
    "hardcore",
    "phonk",
    "shanson",
    "rusestrada",
];

const WORK_GENRES: &[&str] = &[
    "deephouse",
    "house",
    "electronic",
    "synthwave",
    "lofi",
    "chillout",
    "indie",
    "downtempo",
    "funk",
    "nu-disco",
    "triphop",
    "minimal",
    "instrumental",
    "ambient",
    "pop",
    "rusindie",
    "lounge",
    "soundtrack",
];

const WORK_VETO_GENRES: &[&str] = &[
    "metal",
    "rusmetal",
    "hardcore",
    "shanson",
    "lullaby",
    "sleep",
    "rusestrada",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveSources {
    pub yandex: bool,
    pub ytmusic: bool,
    pub deezer: bool,
    pub musicmap: bool,
}

impl Default for WaveSources {
    fn default() -> Self {
        Self {
            yandex: true,
            ytmusic: true,
            deezer: true,
            musicmap: true,
        }
    }
}

impl WaveSources {
    fn parse_str(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.starts_with('{') {
            if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                let has_legacy = v.get("playlists").is_some();
                let has_yandex = v.get("yandex").is_some();
                let mut s = Self {
                    yandex: if has_legacy && !has_yandex {
                        true
                    } else {
                        v.get("yandex").and_then(|x| x.as_bool()).unwrap_or(true)
                    },
                    ytmusic: v.get("ytmusic").and_then(|x| x.as_bool()).unwrap_or(true),
                    deezer: v.get("deezer").and_then(|x| x.as_bool()).unwrap_or(true),
                    musicmap: v.get("musicmap").and_then(|x| x.as_bool()).unwrap_or(true),
                };
                if !s.any_enabled() {
                    s.yandex = true;
                }
                return Some(s);
            }
            return None;
        }

        let set: HashSet<String> = trimmed
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if set.is_empty() {
            return None;
        }
        let has_legacy = set.contains("playlists");
        let has_yandex = set.contains("yandex");
        let mut s = Self {
            yandex: has_yandex || (has_legacy && !has_yandex),
            ytmusic: set.contains("ytmusic"),
            deezer: set.contains("deezer"),
            musicmap: set.contains("musicmap"),
        };
        if !s.any_enabled() {
            s.yandex = true;
        }
        Some(s)
    }

    pub fn from_query_or_pref(query_val: Option<&str>, pref_val: Option<&str>) -> Self {
        if let Some(raw) = query_val {
            if let Some(s) = Self::parse_str(raw) {
                return s;
            }
        }
        if let Some(raw) = pref_val {
            if let Some(s) = Self::parse_str(raw) {
                return s;
            }
        }
        Self::default()
    }

    pub fn any_enabled(&self) -> bool {
        self.yandex || self.ytmusic || self.deezer || self.musicmap
    }

    pub fn active_names(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.yandex {
            out.push("yandex");
        }
        if self.ytmusic {
            out.push("ytmusic");
        }
        if self.deezer {
            out.push("deezer");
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
    popularity: i64,
    genre: String,
    loudness_lufs: Option<f64>,
    has_lyrics: Option<bool>,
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

fn detect_exotic_scripts(s: &str, out: &mut HashSet<&'static str>) {
    for c in s.chars() {
        let script = match c {
            '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' => Some("cjk"),
            '\u{AC00}'..='\u{D7AF}' | '\u{1100}'..='\u{11FF}' => Some("korean"),
            '\u{3040}'..='\u{30FF}' => Some("japanese"),
            '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' => Some("arabic"),
            '\u{0900}'..='\u{097F}' => Some("devanagari"),
            '\u{0E00}'..='\u{0E7F}' => Some("thai"),
            '\u{0590}'..='\u{05FF}' => Some("hebrew"),
            '\u{0370}'..='\u{03FF}' => Some("greek"),
            _ => None,
        };
        if let Some(tag) = script {
            out.insert(tag);
        }
    }
}

fn has_disallowed_exotic_script(track: &Track, allowed: &HashSet<&'static str>) -> bool {
    let mut found = HashSet::new();
    detect_exotic_scripts(&track.title, &mut found);
    detect_exotic_scripts(&track.artist, &mut found);
    found.iter().any(|s| !allowed.contains(s))
}

fn is_noise_track(title: &str, allow_instrumental_version: bool) -> bool {
    let lower = title.to_lowercase();
    if !allow_instrumental_version && lower.contains("instrumental version") {
        return true;
    }
    WAVE_NOISE_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn is_non_music_genre(genre: &str) -> bool {
    if genre.is_empty() {
        return false;
    }
    let g = genre.to_ascii_lowercase();
    NON_MUSIC_GENRES.iter().any(|ng| g == *ng)
}

const SEO_FARM_ARTIST_KEYWORDS: &[&str] = &[
    "relaxing",
    "sleep music",
    "study music",
    "ambient music",
    "piano masters",
    "piano relax",
    "lullaby",
    "white noise",
    "колыбельн",
    "инструментальная мастер",
    "инструментальная музыка",
    "мелодии для",
    "музыка для сна",
    "музыка для релакс",
    "музыка для учебы",
    "музыка для учёбы",
    "спокойная музыка",
    "гармония звуков",
    "zen guru",
    "musica zen",
    "fortepiano spa",
    "piano spa",
    "new age movement",
    "ambient effects",
    "piano jazz collection",
    "massage",
];

fn is_seo_farm_artist(artist: &str) -> bool {
    let lower = artist.to_lowercase();
    SEO_FARM_ARTIST_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn is_russian_track(track: &Track, catalog: &CatalogService) -> bool {
    let meta_genre = catalog
        .get_track_meta(&track.id)
        .map(|m| m.genre)
        .unwrap_or_default();
    if !meta_genre.is_empty() && is_ru_genre(&meta_genre) {
        return true;
    }
    let artist_genres = catalog.get_artist_genres(track.artist_id);
    if artist_genres.iter().any(|g| is_ru_genre(g)) {
        return true;
    }
    if !meta_genre.is_empty()
        && is_foreign_genre(&meta_genre)
        && !has_cyrillic(&track.title)
        && !has_cyrillic(&track.artist)
    {
        return false;
    }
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
    catalog: &CatalogService,
) -> bool {
    if instrumental_ids.contains(&track.id) {
        return true;
    }
    let explicit_title_inst = EXPLICIT_INST_RE.is_match(&track.title);
    if explicit_title_inst {
        return true;
    }
    let meta = catalog.get_track_meta(&track.id);
    let has_lyrics = meta.as_ref().and_then(|m| m.has_lyrics);
    // Hard veto: if Yandex reports lyrics exist and title isn't explicitly "instrumental",
    // this track has vocals and must NOT enter "Без слов".
    if has_lyrics == Some(true) {
        return false;
    }
    if let Some(ref m) = meta {
        if !m.genre.is_empty()
            && INSTRUMENTAL_GENRES
                .iter()
                .any(|g| m.genre.eq_ignore_ascii_case(g))
        {
            return true;
        }
    }
    let artist_genres = catalog.get_artist_genres(track.artist_id);
    if artist_genres.iter().any(|ag| {
        INSTRUMENTAL_GENRES
            .iter()
            .any(|g| ag.eq_ignore_ascii_case(g))
    }) {
        return true;
    }
    if INSTRUMENTAL_RE.is_match(&track.title) || INSTRUMENTAL_RE.is_match(&track.album) {
        return true;
    }
    if let Some(f) = feat {
        if f.tags.iter().any(|t| {
            let tl = t.to_lowercase();
            INSTRUMENTAL_GENRES.iter().any(|g| tl.contains(g))
        }) {
            return true;
        }
    }
    false
}

fn genre_matches(genres: &[String], list: &[&str]) -> bool {
    genres.iter().any(|g| {
        let gl = g.to_ascii_lowercase();
        list.iter().any(|kw| gl == *kw || gl.contains(kw))
    })
}

fn collect_effective_genres(
    track: &Track,
    cand_genre: &str,
    feat: Option<&TrackFeatures>,
    catalog: &CatalogService,
) -> Vec<String> {
    let mut out = Vec::new();
    if !cand_genre.is_empty() {
        out.push(cand_genre.to_ascii_lowercase());
    }
    for g in catalog.get_artist_genres(track.artist_id) {
        let gl = g.to_ascii_lowercase();
        if !out.contains(&gl) {
            out.push(gl);
        }
    }
    if let Some(f) = feat {
        for t in &f.tags {
            let tl = t.to_ascii_lowercase();
            if !out.contains(&tl) {
                out.push(tl);
            }
        }
    }
    out
}

/// Real mood scoring using Yandex genres + r128 loudness (LUFS) + Deezer BPM/gain + title hints,
/// with hard mismatch vetoes so wrong genres never leak into mood presets.
fn score_mood(
    track: &Track,
    cand_genre: &str,
    loudness_lufs: Option<f64>,
    has_lyrics: Option<bool>,
    feat: Option<&TrackFeatures>,
    mood: &str,
    is_curated_mood: bool,
    catalog: &CatalogService,
) -> f64 {
    if mood == "any" {
        return 0.0;
    }
    let title_lower = track.title.to_lowercase();
    let bpm = feat.map(|f| f.bpm).unwrap_or(0.0);
    let gain = feat.map(|f| f.gain).unwrap_or(0.0);
    let genres = collect_effective_genres(track, cand_genre, feat, catalog);

    let mut vetoed = false;
    let mut s = match mood {
        "calm" => {
            let mut sc = 0.0;
            if genre_matches(&genres, CALM_VETO_GENRES) {
                sc -= 8.5;
                vetoed = true;
            }
            if genre_matches(&genres, CALM_GENRES) {
                sc += 3.2;
            }
            if bpm > 0.0 {
                if (55.0..=104.0).contains(&bpm) {
                    sc += 2.5;
                } else if (104.0..=116.0).contains(&bpm) {
                    sc += 0.6;
                } else if bpm > 132.0 {
                    sc -= 8.0;
                    vetoed = true;
                } else if bpm > 118.0 {
                    sc -= 2.2;
                }
            }
            if let Some(lufs) = loudness_lufs {
                if lufs <= -10.5 {
                    sc += 2.0;
                } else if lufs <= -8.5 {
                    sc += 0.6;
                } else if lufs > -6.2 {
                    sc -= 7.5;
                    vetoed = true;
                } else if lufs > -7.2 {
                    sc -= 1.8;
                }
            }
            if gain != 0.0 {
                if gain >= -7.5 {
                    sc += 1.5;
                } else if gain <= -12.0 {
                    sc -= 7.5;
                    vetoed = true;
                } else if gain <= -10.5 {
                    sc -= 1.6;
                }
            }
            if CALM_TITLE_HINTS.iter().any(|h| title_lower.contains(h)) {
                sc += 1.8;
            }
            if track.duration_sec >= 200.0 && track.duration_sec <= 420.0 {
                sc += 0.35;
            }
            sc
        }
        "sad" => {
            let mut sc = 0.0;
            if genre_matches(&genres, SAD_VETO_GENRES) {
                sc -= 8.5;
                vetoed = true;
            }
            if genre_matches(&genres, SAD_GENRES) {
                sc += 3.0;
            }
            if bpm > 0.0 {
                if (56.0..=104.0).contains(&bpm) {
                    sc += 2.6;
                } else if (104.0..=116.0).contains(&bpm) {
                    sc += 0.6;
                } else if bpm > 134.0 {
                    sc -= 8.0;
                    vetoed = true;
                } else if bpm > 120.0 {
                    sc -= 2.0;
                }
            }
            if let Some(lufs) = loudness_lufs {
                if lufs <= -9.5 {
                    sc += 2.0;
                } else if lufs > -6.0 {
                    sc -= 7.5;
                    vetoed = true;
                } else if lufs > -7.0 {
                    sc -= 1.5;
                }
            }
            if gain != 0.0 {
                if gain >= -8.0 {
                    sc += 1.2;
                } else if gain <= -12.0 {
                    sc -= 6.5;
                    vetoed = true;
                }
            }
            if SAD_TITLE_HINTS.iter().any(|h| title_lower.contains(h)) {
                sc += 2.4;
            }
            if CALM_TITLE_HINTS.iter().any(|h| title_lower.contains(h)) {
                sc += 0.8;
            }
            if track.duration_sec >= 180.0 && track.duration_sec <= 380.0 {
                sc += 0.3;
            }
            sc
        }
        "energetic" => {
            let mut sc = 0.0;
            if genre_matches(&genres, ENERGETIC_VETO_GENRES) {
                sc -= 8.5;
                vetoed = true;
            }
            if genre_matches(&genres, ENERGETIC_GENRES) {
                sc += 3.2;
            }
            if bpm > 0.0 {
                if (118.0..=175.0).contains(&bpm) {
                    sc += 2.5;
                } else if (106.0..=118.0).contains(&bpm) {
                    sc += 0.8;
                } else if bpm < 92.0 {
                    sc -= 8.0;
                    vetoed = true;
                }
            }
            if let Some(lufs) = loudness_lufs {
                if lufs >= -8.0 {
                    sc += 1.8;
                } else if lufs < -12.5 {
                    sc -= 7.5;
                    vetoed = true;
                } else if lufs < -10.8 {
                    sc -= 2.0;
                }
            }
            if gain != 0.0 {
                if gain <= -9.2 {
                    sc += 1.4;
                } else if gain >= -5.2 {
                    sc -= 7.5;
                    vetoed = true;
                }
            }
            if CALM_TITLE_HINTS.iter().any(|h| title_lower.contains(h))
                || SAD_TITLE_HINTS.iter().any(|h| title_lower.contains(h))
            {
                sc -= 2.4;
            }
            sc
        }
        "focus" => {
            let mut sc = 0.0;
            let has_focus_g = genre_matches(&genres, FOCUS_GENRES);
            if genre_matches(&genres, FOCUS_VETO_GENRES) {
                sc -= 7.5;
                vetoed = true;
            }
            if has_focus_g {
                sc += 3.2;
            }
            if bpm > 0.0 {
                if (76.0..=124.0).contains(&bpm) {
                    sc += 1.8;
                } else if bpm > 145.0 {
                    sc -= 7.5;
                    vetoed = true;
                }
            }
            if track.is_explicit && !has_focus_g {
                sc -= 4.5;
            } else if !track.is_explicit {
                sc += 0.4;
            }
            if has_lyrics == Some(false) || INSTRUMENTAL_RE.is_match(&track.title) {
                sc += 1.5;
            }
            if CALM_TITLE_HINTS.iter().any(|h| title_lower.contains(h)) {
                sc += 0.9;
            }
            sc
        }
        "work" => {
            let mut sc = 0.0;
            if genre_matches(&genres, WORK_VETO_GENRES) {
                sc -= 7.5;
                vetoed = true;
            }
            if genre_matches(&genres, WORK_GENRES) {
                sc += 3.0;
            }
            if bpm > 0.0 {
                if (86.0..=128.0).contains(&bpm) {
                    sc += 2.0;
                } else if bpm < 66.0 || bpm > 148.0 {
                    sc -= 7.5;
                    vetoed = true;
                }
            }
            if let Some(lufs) = loudness_lufs {
                if (-12.5..=-6.5).contains(&lufs) {
                    sc += 0.9;
                }
            }
            if gain != 0.0 && (-10.8..=-5.0).contains(&gain) {
                sc += 0.8;
            }
            if !track.is_explicit {
                sc += 0.5;
            }
            if WORK_TITLE_HINTS.iter().any(|h| title_lower.contains(h)) {
                sc += 1.6;
            }
            sc
        }
        _ => 0.0,
    };

    if is_curated_mood && !vetoed {
        s += 1.4;
    }
    s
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
                3.0
            } else {
                -8.0
            }
        }
        "foreign" => {
            if is_russian_track(track, catalog) {
                -8.0
            } else {
                1.6
            }
        }
        "instrumental" => {
            if is_instrumental_track(track, feat, instrumental_ids, catalog) {
                4.5
            } else {
                -9.0
            }
        }
        _ => 0.0,
    }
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

/// Resolve an artist name to a Deezer artist, picking highest `nb_fan` matching `artist_key`
/// and rejecting obscure homonyms (< 1500 fans when `nb_fan` is reported).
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
            "/search/artist?q={}&limit=8",
            urlencoding::encode(trimmed)
        ))
        .await
        .ok()?;
    let target_key = artist_key(trimmed);
    let arr = res.get("data")?.as_array()?;
    let mut matches: Vec<(i64, CatalogArtist)> = arr
        .iter()
        .filter_map(|item| {
            let a = CatalogService::normalize_deezer_artist_pub(item);
            let fans = item.get("nb_fan").and_then(|v| v.as_i64()).unwrap_or(0);
            if a.id > 0 && a.id != exclude_artist_id && artist_key(&a.name) == target_key {
                if fans > 0 && fans < MIN_DEEZER_FANS {
                    return None;
                }
                Some((fans, a))
            } else {
                None
            }
        })
        .collect();
    matches.sort_by(|a, b| b.0.cmp(&a.0));
    matches.into_iter().next().map(|(_, a)| a)
}

/// Resolve an artist name preferring Yandex Music, falling back to Deezer (popularity-gated).
async fn resolve_artist_any(
    catalog: &CatalogService,
    name: &str,
    exclude_id: i64,
) -> Option<CatalogArtist> {
    if let Some((ym_raw, ym_name, _genres)) = catalog.resolve_ym_artist_id(name).await {
        let enc_id = encode_ym_id(ym_raw);
        if enc_id != exclude_id && !ym_name.is_empty() {
            return Some(CatalogArtist {
                id: enc_id,
                name: ym_name,
                picture_url: String::new(),
                nb_fan: 0,
                nb_album: 0,
                link: String::new(),
            });
        }
    }
    resolve_artist_on_deezer(catalog, name, exclude_id).await
}

/// Resolve a `(title, artist)` pair preferring Yandex Music, falling back to Deezer.
async fn resolve_track_any(
    catalog: &CatalogService,
    title: &str,
    artist: &str,
    allow_instrumental: bool,
) -> Option<Track> {
    let want_title = norm_title(title);
    let want_artist = artist_key(artist);
    let q = format!("{} {}", artist.trim(), title.trim());

    if let Ok(res) = catalog
        .fetch_yandex(format!(
            "/search?type=track&text={}&page=0",
            urlencoding::encode(&q)
        ))
        .await
    {
        if let Some(arr) = res.pointer("/result/tracks/results").and_then(|v| v.as_array()) {
            for raw in arr.iter().take(6) {
                let t = catalog.normalize_yandex_track(raw);
                if t.id.is_empty() || is_noise_track(&t.title, allow_instrumental) {
                    continue;
                }
                if let Some(meta) = catalog.get_track_meta(&t.id) {
                    if !meta.available || is_non_music_genre(&meta.genre) {
                        continue;
                    }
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
        }
    }

    let res = catalog
        .fetch_deezer(format!("/search/track?q={}&limit=5", urlencoding::encode(&q)))
        .await
        .ok()?;
    let arr = res.get("data")?.as_array()?;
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

/// Source 1: Yandex Music artist brief-info (`similarArtists` + `popularTracks`), cached under `v2_yandex`.
async fn fetch_yandex_artist_signals(
    catalog: &CatalogService,
    db: &MusicDb,
    seed_id: i64,
    ym_raw_id: i64,
) -> (Vec<GraphNeighbor>, Vec<Track>) {
    let cached_nbrs =
        db.get_cached_graph_neighbors_by_source(seed_id, "v2_yandex", GRAPH_CACHE_TTL_MS);
    let cache_key = format!("v2:ym:artist_pop:{ym_raw_id}");
    let cached_tracks = db.get_wave_radio_cache(&cache_key, RADIO_CACHE_TTL_MS);
    if !cached_nbrs.is_empty() && cached_tracks.is_some() {
        return (cached_nbrs, cached_tracks.unwrap_or_default());
    }

    let Ok(val) = catalog
        .fetch_yandex(format!("/artists/{ym_raw_id}/brief-info"))
        .await
    else {
        return (cached_nbrs, cached_tracks.unwrap_or_default());
    };

    // Remember artist genres from albums/artist profile for accurate ru/foreign & mood classification
    let mut genres = Vec::new();
    if let Some(arr) = val.pointer("/result/artist/genres").and_then(|v| v.as_array()) {
        for g in arr {
            if let Some(gs) = g.as_str() {
                if !gs.is_empty() && !genres.contains(&gs.to_ascii_lowercase()) {
                    genres.push(gs.to_ascii_lowercase());
                }
            }
        }
    }
    if let Some(arr) = val.pointer("/result/albums").and_then(|v| v.as_array()) {
        for alb in arr.iter().take(12) {
            if let Some(gs) = alb.get("genre").and_then(|v| v.as_str()) {
                let gl = gs.to_ascii_lowercase();
                if !gl.is_empty() && !genres.contains(&gl) {
                    genres.push(gl);
                }
            }
        }
    }
    if !genres.is_empty() {
        let enc_id = encode_ym_id(ym_raw_id);
        catalog.remember_artist_genres(enc_id, genres.clone());
        catalog.remember_artist_genres(seed_id, genres);
    }

    let mut neighbors = Vec::new();
    let mut seen = HashSet::new();
    if let Some(arr) = val
        .pointer("/result/similarArtists")
        .and_then(|v| v.as_array())
    {
        for (idx, raw) in arr.iter().take(14).enumerate() {
            let a = catalog.normalize_yandex_artist(raw);
            if a.id > 0 && a.id != encode_ym_id(ym_raw_id) && !a.name.is_empty() && seen.insert(a.id)
            {
                let likes = raw
                    .pointer("/counts/tracks")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let pop_boost = if likes >= 15 { 0.15 } else { 0.0 };
                let w = (1.25 - (idx as f64) * 0.055 + pop_boost).max(0.45);
                if let Some(g_arr) = raw.get("genres").and_then(|v| v.as_array()) {
                    let sg: Vec<String> = g_arr
                        .iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_ascii_lowercase()))
                        .collect();
                    if !sg.is_empty() {
                        catalog.remember_artist_genres(a.id, sg);
                    }
                }
                neighbors.push(GraphNeighbor {
                    artist_id: a.id,
                    name: a.name,
                    picture_url: a.picture_url,
                    weight: w,
                    source: "v2_yandex".into(),
                });
            }
        }
    }
    if !neighbors.is_empty() {
        db.save_graph_neighbors(seed_id, "v2_yandex", &neighbors);
    }

    let mut tracks = Vec::new();
    if let Some(arr) = val
        .pointer("/result/popularTracks")
        .and_then(|v| v.as_array())
    {
        for raw in arr.iter().take(18) {
            let t = catalog.normalize_yandex_track(raw);
            if !t.id.is_empty() {
                tracks.push(t);
            }
        }
    }
    if !tracks.is_empty() {
        db.save_wave_radio_cache(&cache_key, "yandex", &tracks);
    }

    (neighbors, tracks)
}

/// Source 1b: Yandex Music track-level `/tracks/{id}/similar` (very high-precision recommendations).
async fn fetch_yandex_track_similar(
    catalog: &CatalogService,
    db: &MusicDb,
    ym_track_raw_id: i64,
) -> Vec<Track> {
    let cache_key = format!("v2:ym:similar:{ym_track_raw_id}");
    if let Some(cached) = db.get_wave_radio_cache(&cache_key, RADIO_CACHE_TTL_MS) {
        return cached;
    }
    let Ok(val) = catalog
        .fetch_yandex(format!("/tracks/{ym_track_raw_id}/similar"))
        .await
    else {
        return vec![];
    };
    let tracks: Vec<Track> = val
        .pointer("/result/similarTracks")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .take(20)
                .map(|r| catalog.normalize_yandex_track(r))
                .filter(|t| !t.id.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if !tracks.is_empty() {
        db.save_wave_radio_cache(&cache_key, "yandex", &tracks);
    }
    tracks
}

/// Source 1c: Fetch curated Yandex Music playlists matching search queries (used for mood, language, instrumental).
async fn fetch_yandex_curated_playlists(
    catalog: &CatalogService,
    db: &MusicDb,
    cache_key: &str,
    queries: &[&str],
    min_likes: i64,
    only_no_lyrics: bool,
) -> Vec<Track> {
    if let Some(cached) = db.get_wave_radio_cache(cache_key, CURATED_PL_CACHE_TTL_MS) {
        if cached.len() >= 10 {
            return cached;
        }
    }

    let search_results = futures_util::future::join_all(queries.iter().map(|q| async move {
        let pls = catalog
            .fetch_yandex(format!(
                "/search?type=playlist&text={}&page=0",
                urlencoding::encode(q)
            ))
            .await
            .ok();
        let trks = if only_no_lyrics {
            catalog
                .fetch_yandex(format!(
                    "/search?type=track&text={}&page=0",
                    urlencoding::encode(q)
                ))
                .await
                .ok()
        } else {
            None
        };
        (pls, trks)
    }))
    .await;

    let mut playlist_refs: Vec<(String, i64, i64)> = Vec::new(); // (uid, kind, likes)
    let mut seen_pl = HashSet::new();
    let mut out_tracks: Vec<Track> = Vec::new();
    let mut seen_tid = HashSet::new();

    for (pl_opt, trk_opt) in search_results {
        if let Some(val) = pl_opt {
            if let Some(arr) = val
                .pointer("/result/playlists/results")
                .and_then(|v| v.as_array())
            {
                let mut candidates: Vec<(String, i64, i64)> = arr
                    .iter()
                    .filter_map(|p| {
                        let uid = p
                            .get("uid")
                            .or_else(|| p.pointer("/owner/uid"))
                            .map(|v| {
                                if let Some(s) = v.as_str() {
                                    s.to_string()
                                } else {
                                    v.as_i64().unwrap_or(0).to_string()
                                }
                            })
                            .unwrap_or_default();
                        let kind = p.get("kind").and_then(|v| v.as_i64()).unwrap_or(0);
                        let count = p.get("trackCount").and_then(|v| v.as_i64()).unwrap_or(0);
                        let likes = p.get("likesCount").and_then(|v| v.as_i64()).unwrap_or(0);
                        if !uid.is_empty()
                            && uid != "0"
                            && kind > 0
                            && (12..=300).contains(&count)
                            && (likes >= min_likes
                                || uid == "413364071"
                                || uid == "103372440"
                                || uid == "960114668")
                        {
                            Some((uid, kind, likes))
                        } else {
                            None
                        }
                    })
                    .collect();
                candidates.sort_by(|a, b| b.2.cmp(&a.2));
                for c in candidates.into_iter().take(2) {
                    if seen_pl.insert((c.0.clone(), c.1)) {
                        playlist_refs.push(c);
                    }
                }
            }
        }
        if let Some(tval) = trk_opt {
            if let Some(arr) = tval
                .pointer("/result/tracks/results")
                .and_then(|v| v.as_array())
            {
                for raw in arr.iter().take(16) {
                    let t = catalog.normalize_yandex_track(raw);
                    if t.id.is_empty() || !seen_tid.insert(t.id.clone()) {
                        continue;
                    }
                    if let Some(meta) = catalog.get_track_meta(&t.id) {
                        if !meta.available || is_non_music_genre(&meta.genre) {
                            continue;
                        }
                        if only_no_lyrics && meta.has_lyrics == Some(true) && !EXPLICIT_INST_RE.is_match(&t.title) {
                            continue;
                        }
                    }
                    out_tracks.push(t);
                }
            }
        }
    }

    let pl_payloads = futures_util::future::join_all(playlist_refs.into_iter().take(4).map(
        |(uid, kind, _)| async move {
            catalog
                .fetch_yandex(format!("/users/{uid}/playlists/{kind}"))
                .await
                .ok()
        },
    ))
    .await;

    for val in pl_payloads.into_iter().flatten() {
        if let Some(arr) = val.pointer("/result/tracks").and_then(|v| v.as_array()) {
            for item in arr.iter().take(45) {
                let raw = item.get("track").unwrap_or(item);
                let t = catalog.normalize_yandex_track(raw);
                if t.id.is_empty() || !seen_tid.insert(t.id.clone()) {
                    continue;
                }
                if let Some(meta) = catalog.get_track_meta(&t.id) {
                    if !meta.available || is_non_music_genre(&meta.genre) {
                        continue;
                    }
                    if only_no_lyrics && meta.has_lyrics == Some(true) && !EXPLICIT_INST_RE.is_match(&t.title) {
                        continue;
                    }
                }
                out_tracks.push(t);
            }
        }
    }

    if !out_tracks.is_empty() {
        db.save_wave_radio_cache(cache_key, "yandex_curated", &out_tracks);
    }
    out_tracks
}

fn instrumental_queries_for_mood(mood: &str) -> &'static [&'static str] {
    match mood {
        "calm" => &[
            "спокойная инструментальная музыка пианино",
            "ambient chill piano instrumental",
            "neoclassical relax",
        ],
        "sad" => &[
            "грустное пианино инструментал",
            "melancholic piano soundtrack",
            "sad instrumental ambient",
        ],
        "energetic" => &[
            "synthwave instrumental energetic",
            "electronic instrumental workout",
            "epic orchestral soundtrack",
        ],
        "focus" => &[
            "музыка для фокуса без слов",
            "lo-fi beats study instrumental",
            "ambient focus coding",
        ],
        "work" => &[
            "музыка для работы без слов",
            "chillhop lofi work beats",
            "deep house instrumental focus",
        ],
        _ => &[
            "инструментальная музыка без слов",
            "lo-fi chill instrumental",
            "неоклассика пианино",
            "soundtrack instrumental",
        ],
    }
}

fn mood_playlist_queries(mood: &str, language: &str) -> &'static [&'static str] {
    match (mood, language) {
        ("sad", "ru") => &["грустные русские песни", "русская меланхолия"],
        ("sad", "foreign") => &["sad pop indie songs", "melancholic alternative"],
        ("sad", _) => &["грустные песни меланхолия", "sad indie ballad"],
        ("calm", "ru") => &["спокойная русская музыка", "русский чилл акустика"],
        ("calm", "foreign") => &["chill acoustic indie", "calm relax indie pop"],
        ("calm", _) => &["спокойная музыка чилл", "chill acoustic relax"],
        ("energetic", "ru") => &["бодрый русский хип-хоп поп", "энергичная русская музыка"],
        ("energetic", "foreign") => &["energetic workout pop dance", "hype hip-hop electronic"],
        ("energetic", _) => &["энергичная музыка для тренировки", "dance pop workout hits"],
        ("focus", "ru") => &["спокойная музыка для концентрации", "русский инди фон"],
        ("focus", _) => &["музыка для концентрации", "indie electronic focus"],
        ("work", "ru") => &["музыка для работы фон", "русский чилл хаус"],
        ("work", _) => &["музыка для работы", "deep house chill work"],
        ("any", "ru") => &["русские хиты", "лучшие русские треки"],
        ("any", "foreign") => &["зарубежные хиты", "global pop hip hop hits"],
        _ => &[],
    }
}

/// Source 2: YouTube Music InnerTube Radio (`RDAMVM`) + "Fans might also like"
/// Verifies artist match before picking videoId/browseId, resolves onto Yandex Music first.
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
        db.get_cached_graph_neighbors_by_source(seed.id, "v2_ytmusic", GRAPH_CACHE_TTL_MS);
    let radio_key = format!("v2:ytmusic:artist:{}", seed.id);
    let cached_tracks = db.get_wave_radio_cache(&radio_key, RADIO_CACHE_TTL_MS);
    if !cached_nbrs.is_empty() && cached_tracks.is_some() {
        return (cached_nbrs, cached_tracks.unwrap_or_default());
    }

    let client = catalog.http_client();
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

    let want_key = artist_key(&seed.name);
    let mut video_id: Option<String> = None;
    let mut browse_id: Option<String> = None;

    // Verify list-item artist match for videoId & browseId rather than blindly grabbing first node
    let mut list_items = Vec::new();
    collect_yt_nodes(&search_json, "musicResponsiveListItemRenderer", &mut list_items);
    for item in list_items {
        let mut texts = Vec::new();
        if let Some(cols) = item.get("flexColumns").and_then(|v| v.as_array()) {
            for col in cols {
                if let Some(t) = col.pointer("/musicResponsiveListItemFlexColumnRenderer/text") {
                    texts.push(runs_text(t));
                }
            }
        }
        let joined = artist_key(&texts.join(" "));
        let matches_seed = !want_key.is_empty() && joined.contains(&want_key);
        if !matches_seed {
            continue;
        }
        if video_id.is_none() {
            let mut ws = Vec::new();
            collect_yt_nodes(item, "watchEndpoint", &mut ws);
            for w in ws {
                if let Some(vid) = w.get("videoId").and_then(|v| v.as_str()) {
                    if vid.len() == 11 {
                        video_id = Some(vid.to_string());
                        break;
                    }
                }
            }
        }
        if browse_id.is_none() {
            let mut bs = Vec::new();
            collect_yt_nodes(item, "browseEndpoint", &mut bs);
            for b in bs {
                if let Some(bid) = b.get("browseId").and_then(|v| v.as_str()) {
                    if bid.starts_with("UC") {
                        browse_id = Some(bid.to_string());
                        break;
                    }
                }
            }
        }
        if video_id.is_some() && browse_id.is_some() {
            break;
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
                .map(|(t, a)| async move { resolve_track_any(catalog, &t, &a, allow_instrumental).await }),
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
                let a = resolve_artist_any(catalog, &name, seed.id).await?;
                Some(GraphNeighbor {
                    artist_id: a.id,
                    name: a.name,
                    picture_url: a.picture_url,
                    weight: (1.15 - (idx as f64) * 0.08).max(0.55),
                    source: "v2_ytmusic".into(),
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
            db.save_graph_neighbors(seed.id, "v2_ytmusic", &out);
        }
        out
    };

    tokio::join!(fans_fut, radio_fut)
}

/// Source 3: Deezer related artists graph (filtered by `nb_fan >= 1500`, cached under `v2_deezer`).
async fn fetch_deezer_neighbors(
    catalog: &CatalogService,
    db: &MusicDb,
    artist_id: i64,
) -> Vec<GraphNeighbor> {
    if decode_ym_id(artist_id).is_some() {
        return vec![];
    }
    let cached = db.get_cached_graph_neighbors_by_source(artist_id, "v2_deezer", GRAPH_CACHE_TTL_MS);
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
                let fans = raw.get("nb_fan").and_then(|v| v.as_i64()).unwrap_or(0);
                if fans > 0 && fans < MIN_DEEZER_FANS {
                    continue;
                }
                let a = CatalogService::normalize_deezer_artist_pub(raw);
                if a.id > 0 && a.id != artist_id && !a.name.is_empty() && seen.insert(a.id) {
                    let w = (1.0 - (idx as f64) * 0.035).max(0.35);
                    neighbors.push(GraphNeighbor {
                        artist_id: a.id,
                        name: a.name,
                        picture_url: a.picture_url,
                        weight: w,
                        source: "v2_deezer".into(),
                    });
                }
            }
        }
    }
    if !neighbors.is_empty() {
        db.save_graph_neighbors(artist_id, "v2_deezer", &neighbors);
    }
    neighbors
}

/// Source 4: Music-Map similar artist graph, resolved onto Yandex Music first (Deezer fallback).
async fn fetch_musicmap_neighbors(
    catalog: &CatalogService,
    db: &MusicDb,
    seed: &SeedArtist,
) -> Vec<GraphNeighbor> {
    if seed.id <= 0 || seed.name.trim().is_empty() {
        return vec![];
    }
    let cached = db.get_cached_graph_neighbors_by_source(seed.id, "v2_musicmap", GRAPH_CACHE_TTL_MS);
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
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
        )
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
            let a = resolve_artist_any(catalog, &name, seed.id).await?;
            Some(GraphNeighbor {
                artist_id: a.id,
                name: a.name,
                picture_url: a.picture_url,
                weight: (0.95 - (idx as f64) * 0.08).max(0.45),
                source: "v2_musicmap".into(),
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
        db.save_graph_neighbors(seed.id, "v2_musicmap", &out);
    }
    out
}

/// Select a diverse, non-repeating wave queue using stochastic Gumbel-top-k,
/// strict language/instrumental enforcement across ALL passes, and explicit character budgets.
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
    user_genres: &HashSet<String>,
    catalog: &CatalogService,
) -> Vec<(Track, String)> {
    let mut rng = rand::thread_rng();

    // Lower temperature when mood or instrumental preset is active so preset scoring dominates
    let temp = if mood != "any" || language == "instrumental" {
        0.42
    } else {
        match character {
            "familiar" => 0.50,
            "discovery" => 0.70,
            _ => 0.62,
        }
    };

    struct Scored {
        cand: Candidate,
        score: f64,
        is_familiar_slot: bool,
    }

    let mut scored: Vec<Scored> = candidates
        .into_iter()
        .filter(|cand| {
            // Strict language / instrumental gate BEFORE scoring so Pass 2 can NEVER leak wrong tracks
            if language == "any" {
                return true;
            }
            if language == "instrumental" {
                let feat = features_map.get(&cand.track.id);
                return is_instrumental_track(&cand.track, feat, instrumental_ids, catalog);
            }
            let is_ru = is_russian_track(&cand.track, catalog);
            if language == "ru" {
                is_ru
            } else {
                !is_ru
            }
        })
        .map(|cand| {
            let feat = features_map.get(&cand.track.id);
            let is_curated_mood = cand.source_kind == "mood_curated" || cand.source_kind == "instrumental";
            let m_score = score_mood(
                &cand.track,
                &cand.genre,
                cand.loudness_lufs,
                cand.has_lyrics,
                feat,
                mood,
                is_curated_mood,
                catalog,
            );
            let l_score = score_language(&cand.track, language, feat, instrumental_ids, catalog);

            let consensus_bonus = (cand.sources.len().saturating_sub(1) as f64) * 1.45;

            // Popularity / quality prior: recognizable tracks beat obscure zero-like uploads
            let pop_prior = if cand.popularity > 0 {
                ((1.0 + cand.popularity as f64).log10() * 0.45).clamp(0.0, 2.2)
            } else if !cand.is_familiar_artist && cand.source_kind != "mood_curated" && cand.source_kind != "instrumental" {
                -0.8
            } else {
                0.0
            };

            // Genre coherence when mood == "any"
            let coherence_bonus = if mood == "any" && !user_genres.is_empty() {
                let c_genres = collect_effective_genres(&cand.track, &cand.genre, feat, catalog);
                if c_genres.iter().any(|g| user_genres.contains(g)) {
                    1.4
                } else {
                    0.0
                }
            } else {
                0.0
            };

            let c_score = match character {
                "discovery" => {
                    if !cand.is_familiar_artist && !cand.is_heard_track {
                        2.6
                    } else if !cand.is_heard_track {
                        0.4
                    } else {
                        -8.0
                    }
                }
                "familiar" => {
                    if cand.source_kind == "forgotten" {
                        3.2
                    } else if cand.is_familiar_artist || cand.is_heard_track {
                        2.4
                    } else {
                        -1.2
                    }
                }
                _ => {
                    if cand.source_kind == "forgotten" {
                        1.0
                    } else if !cand.is_heard_track {
                        0.9
                    } else {
                        -0.4
                    }
                }
            };

            let fatigue_cnt = *recent_artist_counts.get(&cand.track.artist_id).unwrap_or(&0) as f64;
            let fatigue_pen = -(fatigue_cnt * 0.42).min(2.8);

            let session_adj = if session_liked_artists.contains(&cand.track.artist_id) {
                2.2
            } else if session_skipped_artists.contains(&cand.track.artist_id) {
                -5.0
            } else {
                0.0
            };

            let u: f64 = rng.gen_range(0.001..0.999);
            let gumbel = -(-u.ln()).ln() * temp;

            let is_familiar_slot = cand.is_familiar_artist
                || cand.is_heard_track
                || cand.source_kind == "forgotten";

            let total = cand.base_score
                + consensus_bonus
                + pop_prior
                + coherence_bonus
                + m_score
                + l_score
                + c_score
                + fatigue_pen
                + session_adj
                + gumbel;
            Scored {
                cand,
                score: total,
                is_familiar_slot,
            }
        })
        .collect();

    scored.sort_by(|a, b| b.score.total_cmp(&a.score));

    let (min_artist_gap, max_per_artist, familiar_budget, discovery_budget) = match character {
        "familiar" => (
            3usize,
            3usize,
            ((target_len as f64) * 0.80).round() as usize,
            target_len,
        ),
        "discovery" => (5usize, 2usize, 0usize, target_len),
        _ => (
            4usize,
            2usize,
            ((target_len as f64) * 0.45).round() as usize,
            ((target_len as f64) * 0.55).ceil() as usize,
        ),
    };

    let mut chosen: Vec<(Track, String)> = Vec::with_capacity(target_len);
    let mut artist_counts: HashMap<i64, usize> = HashMap::new();
    let mut artist_last_pos: HashMap<i64, usize> = HashMap::new();
    let mut used_idx: HashSet<usize> = HashSet::new();
    let mut familiar_picked = 0usize;
    let mut discovery_picked = 0usize;

    // Pass 1: enforce artist gap, artist cap, AND character slot budgets.
    // Pass 2: relax artist gap/cap/slot budgets, while STRICTLY preserving the language/instrumental filter above!
    for strict_pass in [true, false] {
        if chosen.len() >= target_len {
            break;
        }
        let max_cap = if strict_pass { max_per_artist } else { 5 };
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
                if strict_pass {
                    if item.is_familiar_slot && familiar_picked >= familiar_budget {
                        continue;
                    }
                    if !item.is_familiar_slot && discovery_picked >= discovery_budget {
                        continue;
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
            if scored[i].is_familiar_slot {
                familiar_picked += 1;
            } else {
                discovery_picked += 1;
            }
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

fn candidate_matches_language(
    c: &Candidate,
    language: &str,
    features_map: &HashMap<String, TrackFeatures>,
    instrumental_ids: &HashSet<String>,
    catalog: &CatalogService,
) -> bool {
    match language {
        "ru" => is_russian_track(&c.track, catalog),
        "foreign" => !is_russian_track(&c.track, catalog),
        "instrumental" => {
            is_instrumental_track(&c.track, features_map.get(&c.track.id), instrumental_ids, catalog)
        }
        _ => true,
    }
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

    // Compute exotic scripts that the user actually listens to (e.g. allow Korean only if user has K-pop seeds)
    let mut allowed_exotic_scripts: HashSet<&'static str> = HashSet::new();
    for s in &profile.seed_artists {
        detect_exotic_scripts(&s.name, &mut allowed_exotic_scripts);
    }
    for t in &profile.forgotten_favorites {
        detect_exotic_scripts(&t.title, &mut allowed_exotic_scripts);
        detect_exotic_scripts(&t.artist, &mut allowed_exotic_scripts);
    }

    // Collect user genre profile for coherence when mood == "any"
    let mut user_genres: HashSet<String> = HashSet::new();
    for s in &profile.seed_artists {
        for g in catalog.get_artist_genres(s.id) {
            user_genres.insert(g.to_ascii_lowercase());
        }
    }
    for tid in &profile.liked_track_ids {
        if let Some(m) = catalog.get_track_meta(tid) {
            if !m.genre.is_empty() {
                user_genres.insert(m.genre.to_ascii_lowercase());
            }
        }
    }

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
                            .and_modify(|e| e.1 += 6)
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

    // Language-aware seed filtering/prioritization
    let seed_pool: Vec<SeedArtist> = if params.seed_artist_id.is_some() {
        base_seeds.clone()
    } else if params.language == "ru" {
        let ru_only: Vec<SeedArtist> = base_seeds
            .iter()
            .filter(|s| {
                has_cyrillic(&s.name)
                    || catalog.is_known_ru_artist(s.id)
                    || catalog.get_artist_genres(s.id).iter().any(|g| is_ru_genre(g))
            })
            .cloned()
            .collect();
        if ru_only.len() >= 3 {
            ru_only
        } else {
            base_seeds.clone()
        }
    } else if params.language == "foreign" {
        let fg_only: Vec<SeedArtist> = base_seeds
            .iter()
            .filter(|s| {
                !has_cyrillic(&s.name)
                    && !catalog.is_known_ru_artist(s.id)
                    && !catalog.get_artist_genres(s.id).iter().any(|g| is_ru_genre(g))
            })
            .cloned()
            .collect();
        if fg_only.len() >= 3 {
            fg_only
        } else {
            base_seeds.clone()
        }
    } else {
        base_seeds.clone()
    };

    let is_personalized = !base_seeds.is_empty();
    let seed_id_set: HashSet<i64> = base_seeds.iter().map(|a| a.id).collect();
    let top_seed_set: HashSet<i64> = base_seeds.iter().take(12).map(|a| a.id).collect();

    let sampled_seeds: Vec<SeedArtist> = if is_personalized {
        if params.seed_artist_id.is_some() {
            let mut out = vec![seed_pool[0].clone()];
            if seed_pool.len() > 1 {
                out.extend(weighted_sample_seeds(
                    &seed_pool[1..],
                    3,
                    &profile.wave_recent_artist_counts,
                    &session_liked,
                    &session_skipped,
                ));
            }
            if out[0].name.is_empty() {
                if let Some(ym_raw) = decode_ym_id(out[0].id) {
                    if let Ok(val) = catalog
                        .fetch_yandex(format!("/artists/{ym_raw}/brief-info"))
                        .await
                    {
                        out[0].name = val
                            .pointer("/result/artist/name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                    }
                } else if let Ok(raw) = catalog.fetch_deezer(format!("/artist/{}", out[0].id)).await
                {
                    let a = CatalogService::normalize_deezer_artist_pub(&raw);
                    out[0].name = a.name;
                }
            }
            out
        } else {
            weighted_sample_seeds(
                &seed_pool,
                6,
                &profile.wave_recent_artist_counts,
                &session_liked,
                &session_skipped,
            )
        }
    } else if !allow_instrumental {
        // Cold start: Yandex Music chart top tracks' artists
        let mut cold: Vec<SeedArtist> = Vec::new();
        if let Ok(chart) = catalog.fetch_yandex("/landing3/chart").await {
            let mut seen_c = HashSet::new();
            if let Some(arr) = chart
                .pointer("/result/chart/tracks")
                .and_then(|v| v.as_array())
            {
                for item in arr.iter().take(40) {
                    let raw_t = item.get("track").unwrap_or(item);
                    let t = catalog.normalize_yandex_track(raw_t);
                    if t.artist_id <= 0
                        || disliked_artists.contains(&t.artist_id)
                        || !seen_c.insert(t.artist_id)
                    {
                        continue;
                    }
                    if params.language == "ru" && !is_russian_track(&t, catalog) {
                        continue;
                    }
                    if params.language == "foreign" && is_russian_track(&t, catalog) {
                        continue;
                    }
                    cold.push(SeedArtist {
                        id: t.artist_id,
                        name: t.artist,
                        weight: 5,
                    });
                    if cold.len() >= 18 {
                        break;
                    }
                }
            }
        }
        cold.shuffle(&mut rand::thread_rng());
        cold.truncate(6);
        cold
    } else {
        vec![]
    };

    // Resolve sampled seeds to Yandex Music raw IDs for primary catalog graph queries
    let mut seed_ym_map: HashMap<i64, i64> = HashMap::new();
    let mut familiar_artist_ids: HashSet<i64> = seed_id_set.clone();
    if params.sources.yandex && !allow_instrumental && !sampled_seeds.is_empty() {
        let resolved = futures_util::future::join_all(sampled_seeds.iter().map(|s| async move {
            if let Some(ym_raw) = decode_ym_id(s.id) {
                return Some((s.id, ym_raw, vec![]));
            }
            if !s.name.trim().is_empty() {
                if let Some((ym_raw, _name, genres)) = catalog.resolve_ym_artist_id(&s.name).await {
                    return Some((s.id, ym_raw, genres));
                }
            }
            None
        }))
        .await;
        for item in resolved.into_iter().flatten() {
            let (orig_id, ym_raw, genres) = item;
            seed_ym_map.insert(orig_id, ym_raw);
            let enc = encode_ym_id(ym_raw);
            familiar_artist_ids.insert(enc);
            if !genres.is_empty() {
                catalog.remember_artist_genres(orig_id, genres.clone());
                catalog.remember_artist_genres(enc, genres);
            }
        }
    }

    let src = &params.sources;

    // --- Assemble Candidate Pool helper ---
    let mut raw_candidates: Vec<Candidate> = Vec::new();
    let mut idx_by_id: HashMap<String, usize> = HashMap::new();
    let mut idx_by_isrc: HashMap<String, usize> = HashMap::new();
    let mut idx_by_sig: HashMap<String, usize> = HashMap::new();

    let push_candidate = |raw_candidates: &mut Vec<Candidate>,
                          idx_by_id: &mut HashMap<String, usize>,
                          idx_by_isrc: &mut HashMap<String, usize>,
                          idx_by_sig: &mut HashMap<String, usize>,
                          track: Track,
                          base_score: f64,
                          source_kind: &'static str,
                          source_tags: &[&'static str],
                          reason: String| {
        if track.id.is_empty() || track.title.trim().is_empty() {
            return;
        }
        if track.duration_sec > 0.0 && (track.duration_sec < 45.0 || track.duration_sec > 900.0) {
            return;
        }
        if is_noise_track(&track.title, allow_instrumental)
            || is_seo_farm_artist(&track.artist)
        {
            return;
        }
        if has_disallowed_exotic_script(&track, &allowed_exotic_scripts) {
            return;
        }
        if hard_exclude.contains(&track.id)
            || disliked_tracks.contains(track.id.as_str())
            || disliked_artists.contains(&track.artist_id)
        {
            return;
        }
        if wave_cooldown_set.contains(track.id.as_str())
            || recent_history_set.contains(track.id.as_str())
        {
            return;
        }
        let meta = catalog.get_track_meta(&track.id);
        let (genre, popularity, loudness_lufs, has_lyrics) = if let Some(ref m) = meta {
            if !m.available || is_non_music_genre(&m.genre) {
                return;
            }
            (m.genre.clone(), m.likes_count * 10, m.loudness_lufs, m.has_lyrics)
        } else {
            (String::new(), 0, None, None)
        };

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
            if ex.popularity == 0 && popularity > 0 {
                ex.popularity = popularity;
            }
            if ex.genre.is_empty() && !genre.is_empty() {
                ex.genre = genre;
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
        let is_familiar_artist = familiar_artist_ids.contains(&track.artist_id);
        raw_candidates.push(Candidate {
            track,
            base_score,
            source_kind,
            sources,
            reason,
            is_familiar_artist,
            is_heard_track: is_heard,
            popularity,
            genre,
            loudness_lufs,
            has_lyrics,
        });
    };

    if allow_instrumental {
        // --- Instrumental Mode: curated Yandex instrumental playlists + tracks only ---
        // Skip vocal artist radios, vocal tops, and vocal forgotten favorites!
        let queries = instrumental_queries_for_mood(&params.mood);
        let cache_key = format!("v3:inst:{}", params.mood);
        let inst_tracks =
            fetch_yandex_curated_playlists(catalog, db, &cache_key, queries, 200, true).await;
        let mut shuffled = inst_tracks;
        shuffled.shuffle(&mut rand::thread_rng());
        for t in shuffled {
            push_candidate(
                &mut raw_candidates,
                &mut idx_by_id,
                &mut idx_by_isrc,
                &mut idx_by_sig,
                t,
                3.2,
                "instrumental",
                &["yandex"],
                "Инструментальная подборка".into(),
            );
        }
    } else {
        // --- Standard Modes (any / ru / foreign) ---
        // Stage 1: Parallel multi-source retrieval
        let ym_brief_seeds: Vec<(SeedArtist, i64)> = if src.yandex {
            sampled_seeds
                .iter()
                .filter_map(|s| seed_ym_map.get(&s.id).map(|&ym| (s.clone(), ym)))
                .take(5)
                .collect()
        } else {
            vec![]
        };

        // Pick up to 4 liked/recent `ym:` tracks for high-precision `/tracks/{id}/similar`
        let ym_similar_track_ids: Vec<i64> = if src.yandex {
            profile
                .liked_track_ids
                .iter()
                .chain(profile.recent_track_ids.iter())
                .filter_map(|id| id.strip_prefix("ym:")?.parse::<i64>().ok())
                .filter(|&n| n > 0)
                .take(5)
                .collect()
        } else {
            vec![]
        };

        let curated_queries = if src.yandex
            && (params.mood != "any" || params.language != "any" || !is_personalized)
        {
            mood_playlist_queries(&params.mood, &params.language)
        } else {
            &[]
        };

        let ytmusic_seeds: Vec<SeedArtist> = if src.ytmusic {
            sampled_seeds.iter().take(2).cloned().collect()
        } else {
            vec![]
        };
        let deezer_graph_seeds: Vec<SeedArtist> = if src.deezer {
            sampled_seeds
                .iter()
                .filter(|s| decode_ym_id(s.id).is_none())
                .take(4)
                .cloned()
                .collect()
        } else {
            vec![]
        };
        let deezer_radio_seeds: Vec<SeedArtist> = if src.deezer && (!src.yandex || seed_ym_map.is_empty()) {
            sampled_seeds
                .iter()
                .filter(|s| decode_ym_id(s.id).is_none())
                .take(3)
                .cloned()
                .collect()
        } else {
            vec![]
        };
        let musicmap_seeds: Vec<SeedArtist> = if src.musicmap {
            sampled_seeds.iter().take(2).cloned().collect()
        } else {
            vec![]
        };

        let (
            ym_brief_results,
            ym_similar_results,
            curated_tracks,
            ytmusic_results,
            deezer_graph_results,
            deezer_radio_results,
            musicmap_results,
        ) = tokio::join!(
            futures_util::future::join_all(ym_brief_seeds.iter().map(|(s, ym_raw)| async move {
                let (nbrs, pops) =
                    fetch_yandex_artist_signals(catalog, db, s.id, *ym_raw).await;
                (s.clone(), nbrs, pops)
            })),
            futures_util::future::join_all(ym_similar_track_ids.iter().map(|&tid| async move {
                fetch_yandex_track_similar(catalog, db, tid).await
            })),
            async {
                if curated_queries.is_empty() {
                    vec![]
                } else {
                    let ckey = format!("v3:pl:{}:{}", params.mood, params.language);
                    fetch_yandex_curated_playlists(catalog, db, &ckey, curated_queries, 1000, false)
                        .await
                }
            },
            futures_util::future::join_all(ytmusic_seeds.iter().map(|s| async move {
                let (nbrs, tracks) = fetch_ytmusic_signals(catalog, db, s, false).await;
                (s.clone(), nbrs, tracks)
            })),
            futures_util::future::join_all(deezer_graph_seeds.iter().map(|s| async move {
                let nbrs = fetch_deezer_neighbors(catalog, db, s.id).await;
                (s.clone(), nbrs)
            })),
            futures_util::future::join_all(deezer_radio_seeds.iter().map(|s| async move {
                let list = catalog
                    .fetch_deezer(format!("/artist/{}/radio?limit=35", s.id))
                    .await
                    .ok()
                    .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
                    .unwrap_or_default();
                (s.clone(), list)
            })),
            futures_util::future::join_all(musicmap_seeds.iter().map(|s| async move {
                let nbrs = fetch_musicmap_neighbors(catalog, db, s).await;
                (s.clone(), nbrs)
            }))
        );

        // Multi-source neighbor aggregation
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

        for (seed, nbrs, _) in &ym_brief_results {
            absorb_neighbors(&seed.name, "yandex", nbrs);
        }
        for (seed, nbrs, _) in &ytmusic_results {
            absorb_neighbors(&seed.name, "ytmusic", nbrs);
        }
        for (seed, nbrs) in &deezer_graph_results {
            absorb_neighbors(&seed.name, "deezer", nbrs);
        }
        for (seed, nbrs) in &musicmap_results {
            absorb_neighbors(&seed.name, "musicmap", nbrs);
        }

        let mut ranked_neighbors: Vec<(NeighborAgg, f64)> = {
            let mut rng = rand::thread_rng();
            neighbor_map
                .into_values()
                .filter(|n| {
                    if params.character == "discovery" {
                        !familiar_artist_ids.contains(&n.artist_id)
                    } else {
                        !top_seed_set.contains(&n.artist_id)
                    }
                })
                .map(|n| {
                    let f = *profile
                        .wave_recent_artist_counts
                        .get(&n.artist_id)
                        .unwrap_or(&0) as f64;
                    let multi_bonus = (n.sources.len().saturating_sub(1) as f64) * 1.9;
                    let score = (n.overlap as f64 * 2.1 + n.weight_sum + multi_bonus)
                        / (1.0 + 0.5 * f)
                        + rng.gen_range(0.0..0.9);
                    (n, score)
                })
                .collect()
        };
        ranked_neighbors.sort_by(|a, b| b.1.total_cmp(&a.1));
        let ranked_neighbors: Vec<NeighborAgg> =
            ranked_neighbors.into_iter().map(|(n, _)| n).collect();

        // Stage 2: 1-hop neighbor popular tracks (NO 2-hop in familiar!)
        let neighbor_pick_count = match params.character.as_str() {
            "discovery" => 7,
            "familiar" => 3,
            _ => 5,
        };
        let chosen_neighbors: Vec<(i64, String, usize, HashSet<&'static str>, String)> =
            ranked_neighbors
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

        let two_hop_anchors: Vec<(i64, String)> = if params.character == "discovery" && src.yandex {
            ranked_neighbors
                .iter()
                .filter(|n| decode_ym_id(n.artist_id).is_some())
                .take(2)
                .map(|n| (n.artist_id, n.name.clone()))
                .collect()
        } else {
            vec![]
        };

        let (neighbor_tops, two_hop_briefs) = tokio::join!(
            futures_util::future::join_all(chosen_neighbors.iter().map(
                |(aid, aname, overlap, srcs, via)| async move {
                    if let Some(ym_raw) = decode_ym_id(*aid) {
                        let (_, pops) = fetch_yandex_artist_signals(catalog, db, *aid, ym_raw).await;
                        (*aid, aname.clone(), *overlap, srcs.clone(), via.clone(), pops)
                    } else {
                        let raw_list = catalog.fetch_artist_top_tracks(*aid, 16).await;
                        let tracks: Vec<Track> = raw_list
                            .iter()
                            .map(|r| catalog.normalize_any_track(r))
                            .filter(|t| !t.id.is_empty())
                            .collect();
                        (*aid, aname.clone(), *overlap, srcs.clone(), via.clone(), tracks)
                    }
                }
            )),
            futures_util::future::join_all(two_hop_anchors.iter().map(|(aid, aname)| async move {
                let Some(ym_raw) = decode_ym_id(*aid) else {
                    return (aname.clone(), vec![]);
                };
                let (nbrs, _) = fetch_yandex_artist_signals(catalog, db, *aid, ym_raw).await;
                (aname.clone(), nbrs)
            }))
        );

        let mut hop2_pick: Vec<(i64, String)> = Vec::new();
        let chosen_1hop_set: HashSet<i64> = chosen_neighbors.iter().map(|(id, ..)| *id).collect();
        for (via_name, nbrs) in two_hop_briefs {
            // Take top-weighted 2-hop neighbors (never randomly shuffled obscure ones!)
            let mut sorted_nbrs = nbrs;
            sorted_nbrs.sort_by(|a, b| b.weight.total_cmp(&a.weight));
            for n in sorted_nbrs {
                if decode_ym_id(n.artist_id).is_some()
                    && !familiar_artist_ids.contains(&n.artist_id)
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
                let Some(ym_raw) = decode_ym_id(aid) else {
                    return (via_name, vec![]);
                };
                let (_, pops) = fetch_yandex_artist_signals(catalog, db, aid, ym_raw).await;
                (via_name, pops)
            },
        ))
        .await;

        // 1. Forgotten favorites (skipped in discovery)
        if params.character != "discovery" {
            let mut forgotten = profile.forgotten_favorites.clone();
            forgotten.shuffle(&mut rand::thread_rng());
            for t in forgotten.into_iter().take(16) {
                push_candidate(
                    &mut raw_candidates,
                    &mut idx_by_id,
                    &mut idx_by_isrc,
                    &mut idx_by_sig,
                    t,
                    3.0,
                    "forgotten",
                    &["library"],
                    "Давно не слушали".into(),
                );
            }
        }

        // 2. Yandex track-level `/tracks/{id}/similar`
        for list in ym_similar_results {
            let mut shuffled = list;
            shuffled.shuffle(&mut rand::thread_rng());
            for t in shuffled.into_iter().take(12) {
                push_candidate(
                    &mut raw_candidates,
                    &mut idx_by_id,
                    &mut idx_by_isrc,
                    &mut idx_by_sig,
                    t,
                    3.1,
                    "ym_similar",
                    &["yandex"],
                    "Похоже на ваши лайки".into(),
                );
            }
        }

        // 3. Yandex seed artist popular tracks (skipped in discovery)
        if params.character != "discovery" {
            for (seed, _, pops) in ym_brief_results {
                let reason = if seed.name.is_empty() {
                    "Из ваших любимых артистов".to_string()
                } else {
                    format!("От {}", seed.name)
                };
                let mut shuffled = pops;
                shuffled.shuffle(&mut rand::thread_rng());
                let take_n = if params.character == "familiar" { 10 } else { 6 };
                for t in shuffled.into_iter().take(take_n) {
                    push_candidate(
                        &mut raw_candidates,
                        &mut idx_by_id,
                        &mut idx_by_isrc,
                        &mut idx_by_sig,
                        t,
                        2.5,
                        "seed_pop",
                        &["yandex"],
                        reason.clone(),
                    );
                }
            }
        }

        // 4. Targeted curated mood / language Yandex playlists
        if !curated_tracks.is_empty() {
            let mut shuffled = curated_tracks;
            shuffled.shuffle(&mut rand::thread_rng());
            let reason = match params.mood.as_str() {
                "calm" => "Спокойная подборка",
                "sad" => "Под настроение · грустное",
                "energetic" => "Энергичная подборка",
                "focus" => "Для концентрации",
                "work" => "Для работы",
                _ => match params.language.as_str() {
                    "ru" => "Русская подборка",
                    "foreign" => "Зарубежные хиты",
                    _ => "Популярное сейчас",
                },
            };
            for t in shuffled.into_iter().take(45) {
                push_candidate(
                    &mut raw_candidates,
                    &mut idx_by_id,
                    &mut idx_by_isrc,
                    &mut idx_by_sig,
                    t,
                    if params.mood != "any" { 1.55 } else { 1.2 },
                    "mood_curated",
                    &["yandex"],
                    reason.into(),
                );
            }
        }

        // 5. YouTube Music Neural Radio
        for (seed, _, tracks) in ytmusic_results {
            let reason = if seed.name.is_empty() {
                "Нейромикс YouTube Music".to_string()
            } else {
                format!("Микс по {}", seed.name)
            };
            let mut list = tracks;
            list.shuffle(&mut rand::thread_rng());
            for t in list.into_iter().take(10) {
                push_candidate(
                    &mut raw_candidates,
                    &mut idx_by_id,
                    &mut idx_by_isrc,
                    &mut idx_by_sig,
                    t,
                    2.6,
                    "ytmusic_radio",
                    &["ytmusic"],
                    reason.clone(),
                );
            }
        }

        // 6. Deezer Artist Radio (fallback / when Deezer-only)
        for (seed, list) in deezer_radio_results {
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
            for t in tracks.into_iter().take(16) {
                push_candidate(
                    &mut raw_candidates,
                    &mut idx_by_id,
                    &mut idx_by_isrc,
                    &mut idx_by_sig,
                    t,
                    2.1,
                    "radio",
                    &["deezer"],
                    reason.clone(),
                );
            }
        }

        // 7. 1-hop Multi-Source Neighbors
        for (_aid, _aname, overlap, srcs, via_seed, list) in neighbor_tops {
            let src_vec: Vec<&'static str> = srcs.into_iter().collect();
            let reason = if src_vec.len() >= 2 {
                "Совпадение по нескольким источникам".to_string()
            } else if overlap >= 2 {
                "Совпадает с несколькими вашими артистами".to_string()
            } else if !via_seed.is_empty() {
                format!("Рядом с {via_seed}")
            } else {
                "Новое открытие для вас".to_string()
            };
            let mut tracks = list;
            tracks.shuffle(&mut rand::thread_rng());
            let overlap_boost = (overlap as f64).min(4.0) * 0.65;
            for t in tracks.into_iter().take(8) {
                    if params.language == "foreign"
                        && !is_foreign_genre(
                            &catalog
                                .get_track_meta(&t.id)
                                .map(|m| m.genre)
                                .unwrap_or_default(),
                        )
                        && (has_cyrillic(&via_seed) || catalog.is_known_ru_artist(t.artist_id))
                    {
                        continue;
                    }
                push_candidate(
                    &mut raw_candidates,
                    &mut idx_by_id,
                    &mut idx_by_isrc,
                    &mut idx_by_sig,
                    t,
                    2.2 + overlap_boost,
                    "related_1hop",
                    &src_vec,
                    reason.clone(),
                );
            }
        }

        // 8. 2-hop Discovery Neighbors
        for (via_name, list) in hop2_tops {
            let reason = if via_name.is_empty() {
                "Свежее открытие".to_string()
            } else {
                format!("Открытие через {via_name}")
            };
            let mut tracks = list;
            tracks.shuffle(&mut rand::thread_rng());
            for t in tracks.into_iter().take(6) {
                push_candidate(
                    &mut raw_candidates,
                    &mut idx_by_id,
                    &mut idx_by_isrc,
                    &mut idx_by_sig,
                    t,
                    2.0,
                    "related_2hop",
                    &["yandex"],
                    reason.clone(),
                );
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
            .take(40)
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

    // --- Replenishment pass if strict language/instrumental pool < 16 ---
    let strict_count = raw_candidates
        .iter()
        .filter(|c| {
            candidate_matches_language(c, &params.language, &features_map, &instrumental_ids, catalog)
        })
        .count();

    if strict_count < 16 {
        if allow_instrumental {
            let extra = fetch_yandex_curated_playlists(
                catalog,
                db,
                "v2:inst:any",
                instrumental_queries_for_mood("any"),
                10,
                true,
            )
            .await;
            for t in extra {
                push_candidate(
                    &mut raw_candidates,
                    &mut idx_by_id,
                    &mut idx_by_isrc,
                    &mut idx_by_sig,
                    t,
                    1.6,
                    "instrumental",
                    &["yandex"],
                    "Инструментальная музыка".into(),
                );
            }
        } else if let Ok(chart) = catalog.fetch_yandex("/landing3/chart").await {
            if let Some(arr) = chart
                .pointer("/result/chart/tracks")
                .and_then(|v| v.as_array())
            {
                let mut tracks: Vec<Track> = arr
                    .iter()
                    .map(|item| catalog.normalize_yandex_track(item.get("track").unwrap_or(item)))
                    .collect();
                tracks.shuffle(&mut rand::thread_rng());
                for t in tracks {
                    push_candidate(
                        &mut raw_candidates,
                        &mut idx_by_id,
                        &mut idx_by_isrc,
                        &mut idx_by_sig,
                        t,
                        1.1,
                        "mood_curated",
                        &["yandex"],
                        "Популярное сейчас".into(),
                    );
                }
            }
        }
    }

    // --- Stage 4: Diverse Stochastic Selection (STRICT language/instrumental across all passes) ---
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
        &user_genres,
        catalog,
    );

    let selected_tracks: Vec<Track> = selected.iter().map(|(t, _)| t.clone()).collect();
    let served_ids: Vec<String> = selected_tracks.iter().map(|t| t.id.clone()).collect();
    catalog.remember_served_wave_ids(&served_ids);
    db.record_wave_served(&selected_tracks, &params.mood, &params.session_id);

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
            if let Some(arr) = b
                .pointer("/result/similarArtists")
                .and_then(|v| v.as_array())
            {
                for r in arr.iter().take(6) {
                    personal.push(catalog.normalize_yandex_artist(r));
                }
            }
        }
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
            source: if id.starts_with("ym:") {
                "yandex".into()
            } else {
                "deezer".into()
            },
            deezer_id: id.trim_start_matches("dz:").parse().unwrap_or(0),
            title: title.into(),
            artist: artist.into(),
            artist_id,
            duration_sec: 210.0,
            ..Default::default()
        }
    }

    #[test]
    fn test_wave_sources_csv_json_and_legacy_migration() {
        let s = WaveSources::from_query_or_pref(Some("ytmusic,deezer"), None);
        assert!(!s.yandex && s.ytmusic && s.deezer && !s.musicmap);

        let migrated = WaveSources::from_query_or_pref(None, Some("deezer,ytmusic,playlists,musicmap"));
        assert!(migrated.yandex && migrated.ytmusic && migrated.deezer && migrated.musicmap);

        let json_pref =
            WaveSources::from_query_or_pref(None, Some(r#"{"yandex":true,"ytmusic":false,"deezer":false,"musicmap":true}"#));
        assert!(json_pref.yandex && !json_pref.ytmusic && !json_pref.deezer && json_pref.musicmap);

        let fallback = WaveSources::from_query_or_pref(Some("none"), None);
        assert!(fallback.yandex);
    }

    #[test]
    fn test_ru_vs_foreign_with_latin_rusrap_artist() {
        let catalog = CatalogService::new(reqwest::Client::new());
        let tape = mk_track("ym:1", encode_ym_id(5001), "Big Baby Tape", "Turbo");
        catalog.remember_artist_genres(encode_ym_id(5001), vec!["rusrap".into()]);
        assert!(is_russian_track(&tape, &catalog));

        let weeknd = mk_track("ym:2", encode_ym_id(5002), "The Weeknd", "Blinding Lights");
        catalog.remember_artist_genres(encode_ym_id(5002), vec!["foreignpop".into(), "rnb".into()]);
        assert!(!is_russian_track(&weeknd, &catalog));
    }

    #[test]
    fn test_instrumental_word_boundary_rejects_false_positives() {
        let catalog = CatalogService::new(reqwest::Client::new());
        let ids = HashSet::new();
        for bad_title in ["Lost", "Ghost", "Almost There", "Most Wanted", "Post Malone", "Heartbeat", "Cost of Love"] {
            let t = mk_track("dz:99", 1, "Vocal Artist", bad_title);
            assert!(
                !is_instrumental_track(&t, None, &ids, &catalog),
                "False positive instrumental match for '{bad_title}'"
            );
        }
        for good_title in [
            "Midnight Rain (Instrumental)",
            "Interstellar OST",
            "Piano Solo in A Minor",
            "Без слов",
            "Chillhop Study Session",
        ] {
            let t = mk_track("dz:100", 2, "Composer", good_title);
            assert!(
                is_instrumental_track(&t, None, &ids, &catalog),
                "Expected instrumental match for '{good_title}'"
            );
        }
    }

    #[test]
    fn test_select_diverse_wave_never_leaks_wrong_language_or_vocals() {
        let catalog = CatalogService::new(reqwest::Client::new());
        let mut src = HashSet::new();
        src.insert("yandex");

        let mut cands = Vec::new();
        // Only 2 real instrumentals and 20 vocal songs
        cands.push(Candidate {
            track: mk_track("ym:1", 10, "Einaudi", "Nuvole Bianche (Piano Solo)"),
            base_score: 3.0,
            source_kind: "instrumental",
            sources: src.clone(),
            reason: "Inst".into(),
            is_familiar_artist: false,
            is_heard_track: false,
            popularity: 1000,
            genre: "classical".into(),
            loudness_lufs: Some(-14.0),
            has_lyrics: Some(false),
        });
        cands.push(Candidate {
            track: mk_track("ym:2", 11, "Yiruma", "River Flows (Instrumental)"),
            base_score: 3.0,
            source_kind: "instrumental",
            sources: src.clone(),
            reason: "Inst".into(),
            is_familiar_artist: false,
            is_heard_track: false,
            popularity: 1000,
            genre: "classical".into(),
            loudness_lufs: Some(-13.5),
            has_lyrics: Some(false),
        });
        for i in 10..30 {
            cands.push(Candidate {
                track: mk_track(&format!("ym:{i}"), i, "Pop Star", "Lost Ghost Heartbeat"),
                base_score: 5.0,
                source_kind: "seed_pop",
                sources: src.clone(),
                reason: "Vocal".into(),
                is_familiar_artist: true,
                is_heard_track: false,
                popularity: 50000,
                genre: "pop".into(),
                loudness_lufs: Some(-6.0),
                has_lyrics: Some(true),
            });
        }

        let chosen = select_diverse_wave(
            cands,
            16,
            "balance",
            "calm",
            "instrumental",
            &HashMap::new(),
            &HashSet::new(),
            &HashMap::new(),
            &HashSet::new(),
            &HashSet::new(),
            &HashSet::new(),
            &catalog,
        );
        assert_eq!(chosen.len(), 2, "Pass 2 MUST NEVER leak vocal tracks into instrumental mode!");
    }

    #[test]
    fn test_mood_scoring_and_hard_vetoes() {
        let catalog = CatalogService::new(reqwest::Client::new());
        let slow = mk_track("ym:1", 10, "Artist", "Дождь и грусть (Acoustic)");
        let fast = mk_track("ym:2", 11, "Artist", "Phonk Club Rave");
        let work_trk = mk_track("ym:3", 12, "Artist", "Deep Synth Study Flow");

        let slow_f = TrackFeatures {
            track_id: "ym:1".into(),
            bpm: 74.0,
            gain: -6.0,
            release_year: 2020,
            rank: 500_000,
            tags: vec![],
        };
        let fast_f = TrackFeatures {
            track_id: "ym:2".into(),
            bpm: 148.0,
            gain: -12.6,
            release_year: 2023,
            rank: 500_000,
            tags: vec![],
        };
        let work_f = TrackFeatures {
            track_id: "ym:3".into(),
            bpm: 110.0,
            gain: -8.0,
            release_year: 2022,
            rank: 300_000,
            tags: vec![],
        };

        assert!(
            score_mood(&slow, "acoustic", Some(-12.0), Some(true), Some(&slow_f), "calm", false, &catalog)
                > score_mood(&fast, "phonk", Some(-5.2), Some(false), Some(&fast_f), "calm", false, &catalog) + 10.0
        );
        assert!(
            score_mood(&slow, "indie", Some(-11.0), Some(true), Some(&slow_f), "sad", false, &catalog)
                > score_mood(&fast, "dance", Some(-5.0), Some(false), Some(&fast_f), "sad", false, &catalog) + 10.0
        );
        assert!(
            score_mood(&fast, "dance", Some(-6.5), Some(false), Some(&fast_f), "energetic", false, &catalog)
                > score_mood(&slow, "ambient", Some(-14.0), Some(false), Some(&slow_f), "energetic", false, &catalog) + 10.0
        );
        assert!(
            score_mood(&work_trk, "deephouse", Some(-9.5), Some(false), Some(&work_f), "focus", false, &catalog)
                > score_mood(&fast, "metal", Some(-5.0), Some(false), Some(&fast_f), "focus", false, &catalog) + 8.0
        );
        assert!(
            score_mood(&work_trk, "deephouse", Some(-9.5), Some(false), Some(&work_f), "work", false, &catalog)
                > score_mood(&fast, "metal", Some(-5.0), Some(false), Some(&fast_f), "work", false, &catalog) + 8.0
        );
    }

    #[test]
    fn test_character_slot_budgets() {
        let catalog = CatalogService::new(reqwest::Client::new());
        let mut src = HashSet::new();
        src.insert("yandex");

        let mut cands = Vec::new();
        for i in 1..=25 {
            cands.push(Candidate {
                track: mk_track(&format!("ym:fam{i}"), 100 + i, "FamArtist", &format!("Fam {i}")),
                base_score: 2.5,
                source_kind: "seed_pop",
                sources: src.clone(),
                reason: "Fam".into(),
                is_familiar_artist: true,
                is_heard_track: i <= 10,
                popularity: 10000,
                genre: "pop".into(),
                loudness_lufs: Some(-8.0),
                has_lyrics: Some(true),
            });
        }
        for i in 1..=25 {
            cands.push(Candidate {
                track: mk_track(&format!("ym:new{i}"), 500 + i, "NewArtist", &format!("New {i}")),
                base_score: 2.5,
                source_kind: "related_1hop",
                sources: src.clone(),
                reason: "New".into(),
                is_familiar_artist: false,
                is_heard_track: false,
                popularity: 10000,
                genre: "pop".into(),
                loudness_lufs: Some(-8.0),
                has_lyrics: Some(true),
            });
        }

        let fam = select_diverse_wave(
            cands.clone(),
            20,
            "familiar",
            "any",
            "any",
            &HashMap::new(),
            &HashSet::new(),
            &HashMap::new(),
            &HashSet::new(),
            &HashSet::new(),
            &HashSet::new(),
            &catalog,
        );
        let fam_count = fam.iter().filter(|(t, _)| t.id.starts_with("ym:fam")).count();
        assert!(fam_count >= 14, "Expected >=70% familiar tracks, got {fam_count}/20");

        let disc = select_diverse_wave(
            cands,
            20,
            "discovery",
            "any",
            "any",
            &HashMap::new(),
            &HashSet::new(),
            &HashMap::new(),
            &HashSet::new(),
            &HashSet::new(),
            &HashSet::new(),
            &catalog,
        );
        let heard_in_disc = disc
            .iter()
            .filter(|(t, _)| (1..=10).any(|n| t.id == format!("ym:fam{n}")))
            .count();
        assert_eq!(heard_in_disc, 0, "Discovery mode must include 0 heard tracks");
    }

    #[test]
    fn test_exotic_script_guardrail() {
        let mut allowed = HashSet::new();
        let ar = mk_track("ym:1", 1, "عربي", "أغنية");
        let zh = mk_track("ym:2", 2, "歌手", "中文歌");
        let ko = mk_track("ym:3", 3, "BTS", "봄날");
        let ru = mk_track("ym:4", 4, "Кино", "Группа крови");
        assert!(has_disallowed_exotic_script(&ar, &allowed));
        assert!(has_disallowed_exotic_script(&zh, &allowed));
        assert!(has_disallowed_exotic_script(&ko, &allowed));
        assert!(!has_disallowed_exotic_script(&ru, &allowed));

        allowed.insert("korean");
        assert!(!has_disallowed_exotic_script(&ko, &allowed));
        assert!(has_disallowed_exotic_script(&ar, &allowed));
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
    fn test_noise_track_filters_live_and_improv() {
        assert!(is_noise_track("Piano Sonata No. 4 (Live)", true));
        assert!(is_noise_track("Concert [Live]", true));
        assert!(is_noise_track("Unplugged Live at Wembley", true));
        assert!(is_noise_track("Piano improv 31", true));
        assert!(!is_noise_track("Nuvole Bianche", true));
        assert!(!is_noise_track("Live Forever", true));
    }
}
