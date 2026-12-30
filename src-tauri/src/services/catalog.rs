use crate::db::MusicDb;
use crate::models::{Contributor, EntityIdentity, Track, UserProfile};
use crate::services::catalog_providers::{
    self, is_ytm_id, CatalogProviders, ProviderSearchResult,
};
use crate::services::identity::{
    classify_version, collapse_same_master_tracks, evaluate_artist_link, is_reupload_account_hint,
    match_same_master, source_display_label, titles_match_for_master, versions_compatible,
    ArtistIdentityProfile, IDENTITY_ALGO_VERSION,
};
use crate::services::soundcloud;
use crate::utils::artist_search::{
    alternate_layout, artist_key, edit_distance, fold_yo, resolve_alias, transliterate,
};
use crate::utils::now_ms;
use anyhow::{anyhow, Result};
use dashmap::DashMap;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use unicode_normalization::UnicodeNormalization;

// Legacy records are served by SQLite. Keep the compatibility adapter offline.
const DEEZER_API_BASE: Option<&str> = None;
const YANDEX_API_BASE: &str = "https://api.music.yandex.net";
const ITUNES_API_BASE: &str = "https://itunes.apple.com";
const CACHE_TTL_MS: i64 = 5 * 60 * 1000;
const CACHE_MAX_ENTRIES: usize = 500;

pub const YM_ID_OFFSET: i64 = 10_000_000_000_000;
pub const ITUNES_ID_OFFSET: i64 = 20_000_000_000_000;
pub const SC_ID_OFFSET: i64 = 30_000_000_000_000;
pub use crate::services::catalog_providers::{YTM_ID_MAX, YTM_ID_OFFSET};

#[inline]
pub fn encode_ym_id(ym_id: i64) -> i64 {
    if ym_id > 0 && ym_id < YM_ID_OFFSET {
        YM_ID_OFFSET + ym_id
    } else {
        ym_id
    }
}

#[inline]
pub fn decode_ym_id(id: i64) -> Option<i64> {
    if (YM_ID_OFFSET + 1..ITUNES_ID_OFFSET).contains(&id) {
        Some(id - YM_ID_OFFSET)
    } else {
        None
    }
}

#[inline]
pub fn encode_itunes_id(it_id: i64) -> i64 {
    if it_id > 0 && it_id < YM_ID_OFFSET {
        ITUNES_ID_OFFSET + it_id
    } else {
        it_id
    }
}

#[inline]
pub fn decode_itunes_id(id: i64) -> Option<i64> {
    if (ITUNES_ID_OFFSET + 1..SC_ID_OFFSET).contains(&id) {
        Some(id - ITUNES_ID_OFFSET)
    } else {
        None
    }
}

#[inline]
pub fn encode_sc_id(sc_id: i64) -> i64 {
    if sc_id > 0 && sc_id < YM_ID_OFFSET {
        SC_ID_OFFSET + sc_id
    } else {
        sc_id
    }
}

#[inline]
pub fn decode_sc_id(id: i64) -> Option<i64> {
    if (SC_ID_OFFSET + 1..YTM_ID_OFFSET).contains(&id) {
        Some(id - SC_ID_OFFSET)
    } else {
        None
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackMeta {
    pub language: Option<String>,
    pub genre: String,
    pub likes_count: i64,
    pub loudness_lufs: Option<f64>,
    pub has_lyrics: Option<bool>,
    pub release_year: i64,
    pub available: bool,
}

pub fn is_ru_genre(genre: &str) -> bool {
    matches!(
        genre.to_ascii_lowercase().as_str(),
        "rusrap"
            | "ruspop"
            | "rusrock"
            | "rusestrada"
            | "rusbards"
            | "rusfolk"
            | "shanson"
            | "bard"
            | "rusindie"
            | "rusmetal"
            | "ruspunk"
            | "russoul"
            | "ruselec"
            | "rusalternative"
    )
}

pub fn is_foreign_genre(genre: &str) -> bool {
    matches!(
        genre.to_ascii_lowercase().as_str(),
        "foreignrap"
            | "foreignbard"
            | "kpop"
            | "jpop"
            | "latin"
            | "reggaeton"
            | "afrobeat"
            | "frenchpop"
            | "bollywood"
            | "turkishpop"
            | "italianpop"
            | "spanishpop"
            | "germany"
    )
}

fn yandex_cover_url(raw: &str, size: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let with_size = trimmed.replace("%%", size);
    if with_size.starts_with("http://") || with_size.starts_with("https://") {
        with_size
    } else {
        format!("https://{with_size}")
    }
}

fn itunes_artwork_url(raw: &str, size: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains("100x100bb") {
        trimmed.replace("100x100bb", size)
    } else if trimmed.contains("60x60bb") {
        trimmed.replace("60x60bb", size)
    } else {
        trimmed.to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CatalogArtist {
    pub id: i64,
    pub name: String,
    pub picture_url: String,
    pub nb_fan: i64,
    pub nb_album: i64,
    pub link: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_listeners: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_listeners_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_listeners_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub followers_count: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CatalogAlbum {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub artist_id: i64,
    pub cover_url: String,
    pub release_date: String,
    pub nb_tracks: i64,
    pub record_type: String,
    pub link: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogPlaylist {
    pub id: Value,
    pub title: String,
    pub description: String,
    pub creator: String,
    pub nb_tracks: i64,
    pub cover_url: String,
    pub link: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HomeGenre {
    pub id: i64,
    pub name: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preferred: Option<bool>,
}

const HOME_GENRES: &[(i64, &str)] = &[
    (0, "Всё"),
    (116, "Хип-хоп"),
    (132, "Поп"),
    (152, "Рок"),
    (85, "Альтернатива"),
    (106, "Электроника"),
    (113, "Танцевальная"),
    (165, "R&B"),
    (129, "Джаз"),
    (98, "Классика"),
];

const RU_GENRE_ARTISTS: &[(i64, &[(i64, &str)])] = &[
    (
        116,
        &[
            (14277587, "Big Baby Tape"),
            (5603958, "Скриптонит"),
            (8687202, "Kizaru"),
            (15037981, "OG Buda"),
            (11028668, "MiyaGi & Эндшпиль"),
            (4170146, "Баста"),
            (10216612, "Pharaoh"),
            (8720732, "Macan"),
            (8874422, "ЛСП"),
            (8778868, "GONE.Fludd"),
            (4942575, "Markul"),
            (14097523, "Платина"),
            (10520799, "SALUKI"),
            (1944341, "Mayot"),
            (140431282, "FRIENDLY THUG 52 NGG"),
            (181958547, "ALBLAK 52"),
            (129513512, "Icegergert"),
            (153072532, "madk1d"),
            (50462772, "SODA LUV"),
            (80614422, "BUSHIDO ZHO"),
            (11815291, "T-Fest"),
            (291076, "Oxxxymiron"),
            (57256202, "Miyagi & Andy Panda"),
            (7800506, "OBLADAET"),
        ],
    ),
    (
        132,
        &[
            (12250622, "Zivert"),
            (157286752, "ANNA ASTI"),
            (4315121, "Artik & Asti"),
            (5532315, "Егор Крид"),
            (4512791, "Мот"),
            (5569223, "JONY"),
            (12615805, "HammAli & Navai"),
            (10184856, "Rauf & Faik"),
            (5014953, "Макс Корж"),
            (5810420, "Мари Краймбрери"),
            (4398405, "Полина Гагарина"),
            (4237484, "Руки Вверх"),
            (5854427, "МакSим"),
            (4237486, "Ёлка"),
            (7446926, "FEDUK"),
            (5294157, "Моя Мишель"),
        ],
    ),
    (
        152,
        &[
            (4505880, "Кино"),
            (4237492, "Король и Шут"),
            (4546074, "Би-2"),
            (4394822, "Сплин"),
            (4913467, "Земфира"),
            (296604, "Мумий Тролль"),
            (4487262, "Звери"),
            (73922432, "Три дня дождя"),
            (4937924, "Нервы"),
            (148130, "Noize MC"),
            (12080830, "Пошлая Молли"),
        ],
    ),
    (
        85,
        &[
            (73922432, "Три дня дождя"),
            (11052788, "Монеточка"),
            (12373790, "Дайте танк (!)"),
            (98846202, "Кишлак"),
            (13382351, "ssshhhiiittt!"),
            (73228892, "Molchat Doma"),
            (57812002, "Дора"),
            (13235877, "polnalyubvi"),
            (12080830, "Пошлая Молли"),
            (5578492, "IC3PEAK"),
            (6363110, "Хаски"),
            (207836777, "Комната культуры"),
        ],
    ),
    (
        106,
        &[
            (88333752, "DVRST"),
            (66628592, "lxst cxntury"),
            (5578492, "IC3PEAK"),
            (5535442, "Cream Soda"),
            (73228892, "Molchat Doma"),
            (7968842, "Элджей"),
            (10520799, "SALUKI"),
            (8778868, "GONE.Fludd"),
        ],
    ),
    (
        113,
        &[
            (5535442, "Cream Soda"),
            (12250622, "Zivert"),
            (7968842, "Элджей"),
            (7446926, "FEDUK"),
            (4153472, "Иван Дорн"),
            (4315121, "Artik & Asti"),
            (88333752, "DVRST"),
            (157286752, "ANNA ASTI"),
        ],
    ),
    (
        165,
        &[
            (7448696, "Jah Khalib"),
            (4512791, "Мот"),
            (5569223, "JONY"),
            (10184856, "Rauf & Faik"),
            (12615805, "HammAli & Navai"),
            (4153472, "Иван Дорн"),
            (5603958, "Скриптонит"),
        ],
    ),
    (
        129,
        &[
            (2060, "Bill Evans"),
            (5853, "Chet Baker"),
            (1910, "Miles Davis"),
            (617, "Frank Sinatra"),
        ],
    ),
    (
        98,
        &[
            (364336, "Пётр Чайковский"),
            (70515, "Сергей Рахманинов"),
            (4331, "Ludovico Einaudi"),
        ],
    ),
];

struct CuratedBlueprint {
    id: &'static str,
    genre_id: i64,
    title: &'static str,
    description: &'static str,
    creator: &'static str,
    artist_ids: &'static [i64],
}

const CURATED_RU_PLAYLISTS: &[CuratedBlueprint] = &[
    CuratedBlueprint {
        id: "ru:hits",
        genre_id: 0,
        title: "Главные русские хиты",
        description: "Самые популярные русскоязычные треки прямо сейчас",
        creator: "Подборка",
        artist_ids: &[14277587, 5603958, 12250622, 11028668, 8720732, 157286752, 73922432, 4170146],
    },
    CuratedBlueprint {
        id: "ru:rap",
        genre_id: 116,
        title: "Русский рэп и хип-хоп",
        description: "Главные голоса русскоязычной хип-хоп сцены",
        creator: "Подборка",
        artist_ids: &[14277587, 8687202, 5603958, 15037981, 10216612, 8720732, 4170146, 8874422],
    },
    CuratedBlueprint {
        id: "ru:new-wave",
        genre_id: 116,
        title: "Новая школа",
        description: "Свежий звук: трэп, дрилл и новая волна",
        creator: "Подборка",
        artist_ids: &[14277587, 15037981, 140431282, 181958547, 129513512, 153072532, 14097523, 80614422],
    },
    CuratedBlueprint {
        id: "ru:pop",
        genre_id: 132,
        title: "Русский поп",
        description: "Лёгкие припевы, хиты и любимые голоса",
        creator: "Подборка",
        artist_ids: &[12250622, 157286752, 4315121, 5532315, 4512791, 5569223, 12615805, 5810420],
    },
    CuratedBlueprint {
        id: "ru:rock",
        genre_id: 152,
        title: "Русский рок",
        description: "От культовой классики до современного звучания",
        creator: "Подборка",
        artist_ids: &[4505880, 4237492, 4546074, 4394822, 4913467, 296604, 73922432, 4487262],
    },
    CuratedBlueprint {
        id: "ru:night",
        genre_id: 0,
        title: "Ночной вайб",
        description: "Атмосферные треки для дороги и позднего вечера",
        creator: "Настроение",
        artist_ids: &[5603958, 73922432, 8874422, 10216612, 73228892, 4942575, 10520799, 88333752],
    },
    CuratedBlueprint {
        id: "ru:alt",
        genre_id: 85,
        title: "Инди и альтернатива",
        description: "Честные тексты, пост-панк и гитарный инди",
        creator: "Подборка",
        artist_ids: &[73922432, 11052788, 12373790, 98846202, 13382351, 73228892, 57812002, 12080830],
    },
    CuratedBlueprint {
        id: "ru:electro",
        genre_id: 106,
        title: "Электроника и фонк",
        description: "Фонк, синти и тёмная электроника",
        creator: "Подборка",
        artist_ids: &[88333752, 66628592, 5578492, 5535442, 73228892, 7968842],
    },
    CuratedBlueprint {
        id: "ru:dance",
        genre_id: 113,
        title: "Танцевальные хиты",
        description: "Энергичные биты для движения и вечеринки",
        creator: "Подборка",
        artist_ids: &[5535442, 12250622, 7968842, 7446926, 4153472, 4315121],
    },
    CuratedBlueprint {
        id: "ru:rnb",
        genre_id: 165,
        title: "Лирика и R&B",
        description: "Плавный грув, соул и романтичное звучание",
        creator: "Подборка",
        artist_ids: &[7448696, 4512791, 5569223, 10184856, 12615805, 4153472],
    },
    CuratedBlueprint {
        id: "ru:jazz",
        genre_id: 129,
        title: "Вечерний джаз",
        description: "Спокойный джаз для работы и отдыха",
        creator: "Подборка",
        artist_ids: &[2060, 5853, 1910, 617],
    },
    CuratedBlueprint {
        id: "ru:classic",
        genre_id: 98,
        title: "Классика на все времена",
        description: "Чайковский, Рахманинов и неоклассика",
        creator: "Подборка",
        artist_ids: &[364336, 70515, 4331],
    },
];

const NOISE_KEYWORDS: &[&str] = &[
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
    "instrumental version",
    "originally performed",
    "made famous by",
    "cover version",
    "type beat",
    "prodby",
    "prod by",
    "minus one",
    "минусовка",
];

static RU_INDEX: Lazy<(HashMap<i64, Vec<i64>>, HashSet<i64>, HashMap<i64, &'static str>)> =
    Lazy::new(|| {
        let mut genres: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut ids: HashSet<i64> = HashSet::new();
        let mut names: HashMap<i64, &'static str> = HashMap::new();
        for &(gid, list) in RU_GENRE_ARTISTS {
            for &(aid, name) in list {
                names.entry(aid).or_insert(name);
                if (!matches!(gid, 129 | 98)) || aid == 364336 || aid == 70515 {
                    ids.insert(aid);
                }
                let entry = genres.entry(aid).or_default();
                if !entry.contains(&gid) {
                    entry.push(gid);
                }
            }
        }
        (genres, ids, names)
    });

#[allow(dead_code)]
fn map_deezer_genre(raw: i64) -> Option<i64> {
    match raw {
        116..=118 => Some(116),
        132 | 133 => Some(132),
        152..=155 => Some(152),
        85..=87 => Some(85),
        106..=109 => Some(106),
        113 | 114 => Some(113),
        165..=167 => Some(165),
        129 | 130 => Some(129),
        98 | 99 => Some(98),
        _ => None,
    }
}

fn norm_text(s: &str) -> String {
    let folded = fold_yo(s).to_lowercase();
    let mut out = String::with_capacity(folded.len());
    let mut prev_space = true;
    for ch in folded.nfkd() {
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
    let n = norm_text(s);
    if n.is_empty() {
        vec![]
    } else {
        n.split(' ').map(|t| t.to_string()).collect()
    }
}

fn has_cyrillic(s: &str) -> bool {
    s.chars()
        .any(|c| ('а'..='я').contains(&c) || ('А'..='Я').contains(&c) || c == 'ё' || c == 'Ё')
}

struct QueryForm {
    norm: String,
    key: String,
    tokens: Vec<String>,
}

fn build_query_forms(query: &str) -> Vec<QueryForm> {
    let raw = query.trim();
    let alias = resolve_alias(raw);
    let roman = transliterate(raw);
    let mut forms = Vec::new();
    let mut seen = HashSet::new();
    for text in [raw.to_string(), alias, roman] {
        let norm = norm_text(&text);
        let key = artist_key(&text);
        if norm.is_empty() || !seen.insert(format!("{norm}|{key}")) {
            continue;
        }
        let tokens = tokenize(&norm);
        forms.push(QueryForm { norm, key, tokens });
    }
    forms
}

fn token_match_quality(q_tok: &str, c_tokens: &[String], c_keys: &[String]) -> f64 {
    if q_tok.is_empty() {
        return 0.0;
    }
    let q_key = artist_key(q_tok);
    for (ct, ck) in c_tokens.iter().zip(c_keys.iter()) {
        if ct == q_tok || (!q_key.is_empty() && ck == &q_key) {
            return 1.0;
        }
    }
    for (ct, ck) in c_tokens.iter().zip(c_keys.iter()) {
        if ct.starts_with(q_tok) || (q_key.len() >= 2 && ck.starts_with(&q_key)) {
            return 0.82;
        }
    }
    let q_len = q_tok.chars().count();
    if q_len >= 4 {
        let max_dist = if q_len >= 7 { 2 } else { 1 };
        for (ct, ck) in c_tokens.iter().zip(c_keys.iter()) {
            if ct.chars().count() >= 3 && edit_distance(q_tok, ct, max_dist) <= max_dist {
                return 0.62;
            }
            if q_key.chars().count() >= 4
                && ck.chars().count() >= 3
                && edit_distance(&q_key, ck, max_dist) <= max_dist
            {
                return 0.58;
            }
        }
    }
    0.0
}

fn field_match_score(query_forms: &[QueryForm], candidate_text: &str, field_weight: f64) -> f64 {
    let c_norm = norm_text(candidate_text);
    if c_norm.is_empty() {
        return 0.0;
    }
    let c_key = artist_key(candidate_text);
    let c_tokens: Vec<String> = c_norm.split(' ').map(|s| s.to_string()).collect();
    let c_keys: Vec<String> = c_tokens.iter().map(|t| artist_key(t)).collect();
    let mut best = 0.0f64;

    for form in query_forms {
        if form.norm.is_empty() {
            continue;
        }
        let score = if c_norm == form.norm || (!form.key.is_empty() && c_key == form.key) {
            100.0
        } else if c_norm.starts_with(&form.norm)
            || (form.key.len() >= 3 && c_key.starts_with(&form.key))
        {
            78.0
        } else if c_norm.contains(&form.norm) || (form.key.len() >= 3 && c_key.contains(&form.key))
        {
            56.0
        } else if !form.tokens.is_empty() {
            let mut sum = 0.0;
            let mut matched = 0usize;
            for qt in &form.tokens {
                let q = token_match_quality(qt, &c_tokens, &c_keys);
                if q > 0.0 {
                    sum += q;
                    matched += 1;
                }
            }
            if matched > 0 {
                let ratio = sum / form.tokens.len() as f64;
                let bonus = if matched == form.tokens.len() { 14.0 } else { 0.0 };
                ratio * 44.0 + bonus
            } else {
                0.0
            }
        } else {
            0.0
        };
        if score > best {
            best = score;
        }
    }
    best * field_weight
}

fn noise_penalty(title: &str, query_lower: &str) -> f64 {
    let lower = title.to_lowercase();
    for kw in NOISE_KEYWORDS {
        if lower.contains(kw) && !query_lower.contains(kw) {
            return -38.0;
        }
    }
    0.0
}

fn interleave_by_artist(lists: Vec<Vec<Track>>, limit: usize) -> Vec<Track> {
    let mut queues: Vec<std::collections::VecDeque<Track>> =
        lists.into_iter().map(Into::into).collect();
    let mut out = Vec::with_capacity(limit);
    let mut seen = HashSet::new();
    while out.len() < limit && queues.iter().any(|q| !q.is_empty()) {
        for q in &mut queues {
            while let Some(t) = q.pop_front() {
                if t.id.is_empty() || seen.contains(&t.id) {
                    continue;
                }
                let isrc_key = if !t.isrc.is_empty() {
                    Some(format!("isrc:{}", t.isrc))
                } else {
                    None
                };
                if let Some(ref k) = isrc_key {
                    if seen.contains(k) {
                        continue;
                    }
                    seen.insert(k.clone());
                }
                seen.insert(t.id.clone());
                out.push(t);
                break;
            }
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

fn unique_recordings(tracks: Vec<Track>) -> Vec<Track> {
    let mut seen = HashSet::new();
    tracks
        .into_iter()
        .filter(|t| {
            if seen.contains(&t.id) || (!t.isrc.is_empty() && seen.contains(&t.isrc)) {
                return false;
            }
            seen.insert(t.id.clone());
            if !t.isrc.is_empty() {
                seen.insert(t.isrc.clone());
            }
            true
        })
        .collect()
}

fn deduplicate_tracks_smart(tracks: Vec<Track>) -> Vec<Track> {
    let mut seen_id = HashSet::new();
    let mut seen_sig = HashSet::new();
    let mut out = Vec::new();
    for t in tracks {
        if t.id.is_empty() || seen_id.contains(&t.id) {
            continue;
        }
        let isrc_key = if !t.isrc.is_empty() {
            Some(format!("isrc:{}", t.isrc))
        } else {
            None
        };
        if let Some(ref k) = isrc_key {
            if seen_id.contains(k) {
                continue;
            }
        }
        let sig = format!("{}|{}|{}|{}|{}", t.artist_id, artist_key(&t.artist),
            norm_text(&t.title), t.duration_sec.round(), t.isrc);
        if t.artist_id != 0 && t.duration_sec > 0.0 && seen_sig.contains(&sig) {
            continue;
        }
        seen_id.insert(t.id.clone());
        if let Some(k) = isrc_key {
            seen_id.insert(k);
        }
        seen_sig.insert(sig);
        out.push(t);
    }
    out
}

fn extract_albums_from_tracks(tracks: &[Track]) -> Vec<CatalogAlbum> {
    let mut seen = HashSet::new();
    let mut albums = Vec::new();
    for t in tracks {
        if t.album_id <= 0 || t.album.is_empty() || !seen.insert(t.album_id) {
            continue;
        }
        albums.push(CatalogAlbum {
            id: t.album_id,
            title: t.album.clone(),
            artist: t.artist.clone(),
            artist_id: t.artist_id,
            cover_url: t.cover_url.clone(),
            release_date: String::new(),
            nb_tracks: 0,
            record_type: "album".to_string(),
            link: if let Some(id) = decode_ym_id(t.album_id) {
                format!("https://music.yandex.ru/album/{id}")
            } else if let Some(id) = decode_itunes_id(t.album_id) {
                format!("https://music.apple.com/album/{id}")
            } else {
                String::new()
            },
            source: Some(t.source.clone()),
            source_label: Some(source_display_label(&t.source)),
            native_id: None,
        });
        if albums.len() >= 12 {
            break;
        }
    }
    albums
}

fn rotate_slice<T: Copy>(list: &[T], count: usize, offset: usize) -> Vec<T> {
    if list.is_empty() {
        return vec![];
    }
    let start = offset % list.len();
    (0..count.min(list.len()))
        .map(|i| list[(start + i) % list.len()])
        .collect()
}

pub struct CatalogService {
    client: Client,
    db: Option<Arc<MusicDb>>,
    semaphore: Arc<Semaphore>,
    yandex_sem: Arc<Semaphore>,
    itunes_sem: Arc<Semaphore>,
    cache: Mutex<HashMap<String, (Value, i64)>>,
    track_ranks: DashMap<String, i64>,
    pub track_meta: DashMap<String, TrackMeta>,
    pub artist_genres: DashMap<i64, Vec<String>>,
    pub artist_likes: DashMap<i64, i64>,
    curated_cache: Mutex<HashMap<String, (CatalogPlaylist, Vec<Track>, i64)>>,
    recent_wave_served: Mutex<Vec<(String, i64)>>,
    ytm_native_ids: DashMap<(String, i64), String>,
    ytm_artist_songs_browse: DashMap<i64, String>,
    ytm_continuations: Mutex<HashMap<(String, usize), (String, i64)>>,
    supplements_cache: Mutex<HashMap<String, (Value, i64)>>,
}

impl CatalogService {
    pub fn new(client: Client) -> Arc<Self> {
        Self::with_db(client, None)
    }

    pub fn with_db(client: Client, db: Option<Arc<MusicDb>>) -> Arc<Self> {
        Arc::new(Self {
            client,
            db,
            semaphore: Arc::new(Semaphore::new(6)),
            yandex_sem: Arc::new(Semaphore::new(6)),
            itunes_sem: Arc::new(Semaphore::new(4)),
            cache: Mutex::new(HashMap::new()),
            track_ranks: DashMap::new(),
            track_meta: DashMap::new(),
            artist_genres: DashMap::new(),
            artist_likes: DashMap::new(),
            curated_cache: Mutex::new(HashMap::new()),
            recent_wave_served: Mutex::new(Vec::new()),
            ytm_native_ids: DashMap::new(),
            ytm_artist_songs_browse: DashMap::new(),
            ytm_continuations: Mutex::new(HashMap::new()),
            supplements_cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn register_ytm_artist_songs_browse_id(&self, encoded_id: i64, browse_id: &str) {
        if encoded_id <= 0 || browse_id.trim().is_empty() {
            return;
        }
        if self.ytm_artist_songs_browse.len() > 4000 {
            self.ytm_artist_songs_browse.clear();
        }
        self.ytm_artist_songs_browse
            .insert(encoded_id, browse_id.trim().to_string());
    }

    pub fn get_ytm_artist_songs_browse_id(&self, encoded_id: i64) -> Option<String> {
        self.ytm_artist_songs_browse
            .get(&encoded_id)
            .map(|v| v.clone())
    }

    fn artist_service_and_native(&self, id: i64) -> Option<(&'static str, String)> {
        if let Some(ym_id) = decode_ym_id(id) {
            return Some(("yandex", ym_id.to_string()));
        }
        if let Some(sc_id) = decode_sc_id(id) {
            return Some(("soundcloud", sc_id.to_string()));
        }
        if let Some(it_id) = decode_itunes_id(id) {
            return Some(("itunes", it_id.to_string()));
        }
        if is_ytm_id(id) {
            if let Some(bid) = self.resolve_ytm_native_id("artist", id) {
                return Some(("ytmusic", bid));
            }
        }
        if id > 0 && id < YM_ID_OFFSET {
            return Some(("deezer", id.to_string()));
        }
        None
    }

    fn find_linked_artist_native_id(
        &self,
        source_service: &str,
        source_native_id: &str,
        target_service: &str,
    ) -> Option<String> {
        let db = self.db.as_ref()?;
        let self_key = format!("{source_service}:{source_native_id}");
        let prefix = format!("{target_service}:");
        for link in db.get_identity_links_for_key("artist", &self_key) {
            let other = if link.left_key == self_key {
                &link.right_key
            } else {
                &link.left_key
            };
            if let Some(rest) = other.strip_prefix(&prefix) {
                if !rest.is_empty() {
                    return Some(rest.to_string());
                }
            }
        }
        None
    }

    fn encoded_id_for_artist_key(&self, key: &str) -> Option<i64> {
        let (svc, native) = key.split_once(':')?;
        match svc {
            "yandex" => native.parse::<i64>().ok().map(encode_ym_id),
            "soundcloud" => native.parse::<i64>().ok().map(encode_sc_id),
            "itunes" => native.parse::<i64>().ok().map(encode_itunes_id),
            "ytmusic" => Some(catalog_providers::encode_ytm_id("artist", native)),
            "deezer" => native.parse::<i64>().ok().filter(|&n| n > 0),
            _ => None,
        }
    }

    fn linked_encoded_artist_ids(
        &self,
        service: &str,
        native_id: &str,
        self_encoded_id: i64,
        requested_id: Option<i64>,
    ) -> Vec<i64> {
        let mut ids = Vec::new();
        let mut push_unique = |v: i64| {
            if v > 0 && !ids.contains(&v) {
                ids.push(v);
            }
        };
        push_unique(self_encoded_id);
        if let Some(req) = requested_id {
            push_unique(req);
        }
        if let Some(ref db) = self.db {
            let self_key = format!("{service}:{native_id}");
            for link in db.get_identity_links_for_key("artist", &self_key) {
                let other = if link.left_key == self_key {
                    &link.right_key
                } else {
                    &link.left_key
                };
                if let Some(enc) = self.encoded_id_for_artist_key(other) {
                    push_unique(enc);
                }
            }
        }
        ids
    }

    fn are_artists_linked_in_db(&self, a: &CatalogArtist, b: &CatalogArtist) -> bool {
        let Some(ref db) = self.db else {
            return false;
        };
        let (Some((sa, na)), Some((sb, nb))) = (
            self.artist_service_and_native(a.id),
            self.artist_service_and_native(b.id),
        ) else {
            return false;
        };
        if sa == sb && na == nb {
            return true;
        }
        let ka = format!("{sa}:{na}");
        let kb = format!("{sb}:{nb}");
        db.get_identity_links_for_key("artist", &ka)
            .iter()
            .any(|l| (l.left_key == ka && l.right_key == kb) || (l.left_key == kb && l.right_key == ka))
    }

    pub fn register_ytm_entity(
        &self,
        entity_type: &str,
        native_id: &str,
        encoded_id: i64,
        display_name: &str,
        source_url: &str,
    ) {
        if native_id.is_empty() || encoded_id <= 0 {
            return;
        }
        if self.ytm_native_ids.len() > 12_000 {
            self.ytm_native_ids.clear();
        }
        self.ytm_native_ids
            .insert((entity_type.to_string(), encoded_id), native_id.to_string());
        if let Some(ref db) = self.db {
            db.upsert_entity_identity(&EntityIdentity {
                entity_type: entity_type.to_string(),
                service: "ytmusic".to_string(),
                native_id: native_id.to_string(),
                encoded_id,
                track_id: String::new(),
                canonical_id: String::new(),
                display_name: display_name.to_string(),
                source_url: source_url.to_string(),
                extra_json: "{}".to_string(),
                algo_version: IDENTITY_ALGO_VERSION.to_string(),
                updated_at: now_ms(),
            });
        }
    }

    pub fn resolve_ytm_native_id(&self, entity_type: &str, encoded_id: i64) -> Option<String> {
        if let Some(val) = self.ytm_native_ids.get(&(entity_type.to_string(), encoded_id)) {
            return Some(val.clone());
        }
        if let Some(ref db) = self.db {
            if let Some(id) = db.get_entity_identity_by_encoded(entity_type, encoded_id) {
                if id.service == "ytmusic" && !id.native_id.is_empty() {
                    self.ytm_native_ids
                        .insert((entity_type.to_string(), encoded_id), id.native_id.clone());
                    return Some(id.native_id);
                }
            }
        }
        None
    }

    pub fn store_ytm_continuation(&self, query: &str, page: usize, token: String) {
        let mut map = self.ytm_continuations.lock();
        if map.len() > 200 {
            let now = now_ms();
            map.retain(|_, (_, exp)| *exp > now);
            if map.len() > 200 {
                map.clear();
            }
        }
        map.insert((query.to_lowercase(), page), (token, now_ms() + CACHE_TTL_MS));
    }

    pub fn get_ytm_continuation(&self, query: &str, page: usize) -> Option<String> {
        let mut map = self.ytm_continuations.lock();
        let key = (query.to_lowercase(), page);
        if let Some((tok, exp)) = map.get(&key) {
            if now_ms() < *exp {
                return Some(tok.clone());
            }
            map.remove(&key);
        }
        None
    }

    pub fn http_client(&self) -> &Client {
        &self.client
    }

    pub fn is_known_ru_artist(&self, artist_id: i64) -> bool {
        if RU_INDEX.1.contains(&artist_id) {
            return true;
        }
        if let Some(genres) = self.artist_genres.get(&artist_id) {
            if genres.iter().any(|g| is_ru_genre(g)) {
                return true;
            }
        }
        false
    }

    pub fn get_track_meta(&self, track_id: &str) -> Option<TrackMeta> {
        self.track_meta.get(track_id).map(|m| m.clone())
    }

    pub fn get_artist_genres(&self, artist_id: i64) -> Vec<String> {
        self.artist_genres
            .get(&artist_id)
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn remember_artist_genres(&self, artist_id: i64, genres: Vec<String>) {
        if artist_id <= 0 || genres.is_empty() {
            return;
        }
        if self.artist_genres.len() > 8000 {
            self.artist_genres.clear();
        }
        self.artist_genres.insert(artist_id, genres);
    }

    pub fn normalize_deezer_artist_pub(raw: &Value) -> CatalogArtist {
        Self::normalize_deezer_artist(raw)
    }

    pub fn normalize_yandex_artist(&self, raw: &Value) -> CatalogArtist {
        let raw_id = raw
            .get("id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(0);
        let id = encode_ym_id(raw_id);
        let name = raw
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let cover_uri = raw
            .pointer("/cover/uri")
            .or_else(|| raw.get("ogImage"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let picture_url = yandex_cover_url(cover_uri, "600x600");
        let nb_album = raw
            .pointer("/counts/directAlbums")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let likes_cnt = raw
            .get("likesCount")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        // Likes and catalogue size provide no monthly listener measurement.
        let nb_fan = 0;
        if id > 0 && likes_cnt > 0 {
            if self.artist_likes.len() > 8000 {
                self.artist_likes.clear();
            }
            self.artist_likes.insert(id, likes_cnt);
        }
        if let Some(arr) = raw.get("genres").and_then(|v| v.as_array()) {
            let genres: Vec<String> = arr
                .iter()
                .filter_map(|g| g.as_str().map(|s| s.to_ascii_lowercase()))
                .filter(|s| !s.is_empty())
                .collect();
            if !genres.is_empty() {
                self.remember_artist_genres(id, genres);
            }
        }
        CatalogArtist {
            id,
            name,
            picture_url,
            nb_fan,
            nb_album,
            link: format!("https://music.yandex.ru/artist/{raw_id}"),
            source: Some("yandex".into()),
            source_label: Some("Яндекс Музыка".into()),
            monthly_listeners: None,
            monthly_listeners_label: None,
            monthly_listeners_source: None,
            verified: None,
            native_id: (raw_id > 0).then(|| raw_id.to_string()),
            followers_count: None,
        }
    }

    pub fn normalize_yandex_album(&self, raw: &Value) -> CatalogAlbum {
        let raw_id = raw
            .get("id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(0);
        let id = encode_ym_id(raw_id);
        let cover_uri = raw
            .get("coverUri")
            .or_else(|| raw.get("ogImage"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let cover_url = yandex_cover_url(cover_uri, "600x600");
        let first_artist = raw
            .get("artists")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first());
        let artist_raw_id = first_artist
            .and_then(|a| a.get("id"))
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(0);
        let artist_name = first_artist
            .and_then(|a| a.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let release_date = raw
            .get("releaseDate")
            .and_then(|v| v.as_str())
            .and_then(|s| s.get(0..10))
            .map(|s| s.to_string())
            .or_else(|| raw.get("year").and_then(|v| v.as_i64()).map(|y| format!("{y}-01-01")))
            .unwrap_or_default();
        let record_type = match raw.get("type").and_then(|v| v.as_str()).unwrap_or("album") {
            "single" => "single",
            "compilation" => "compilation",
            _ => "album",
        }
        .to_string();
        CatalogAlbum {
            id,
            title: raw
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            artist: artist_name,
            artist_id: encode_ym_id(artist_raw_id),
            cover_url,
            release_date,
            nb_tracks: raw.get("trackCount").and_then(|v| v.as_i64()).unwrap_or(0),
            record_type,
            link: format!("https://music.yandex.ru/album/{raw_id}"),
            source: Some("yandex".into()),
            source_label: Some("Яндекс Музыка".into()),
            native_id: (raw_id > 0).then(|| raw_id.to_string()),
        }
    }

    pub fn normalize_yandex_track(&self, raw: &Value) -> Track {
        let raw_id = raw
            .get("id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(0);
        let id = format!("ym:{raw_id}");
        let title_base = raw
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let version = raw
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let title = if !version.is_empty() && !title_base.to_lowercase().contains(&version.to_lowercase()) {
            format!("{title_base} ({version})")
        } else {
            title_base.to_string()
        };

        let mut contributors = Vec::new();
        if let Some(arr) = raw.get("artists").and_then(|v| v.as_array()) {
            for a in arr {
                let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
                let a_raw = a
                    .get("id")
                    .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                    .unwrap_or(0);
                if !name.is_empty() {
                    let enc_id = encode_ym_id(a_raw);
                    contributors.push(Contributor {
                        id: enc_id,
                        name: name.to_string(),
                    });
                }
            }
        }
        let primary_artist = contributors
            .first()
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let primary_artist_id = contributors.first().map(|c| c.id).unwrap_or(0);

        let first_album = raw
            .get("albums")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first());
        let album_raw_id = first_album
            .and_then(|a| a.get("id"))
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(0);
        let album_title = first_album
            .and_then(|a| a.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let cover_uri = raw
            .get("coverUri")
            .or_else(|| first_album.and_then(|a| a.get("coverUri")))
            .or_else(|| raw.get("ogImage"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let cover_url = yandex_cover_url(cover_uri, "600x600");
        let duration_sec = raw
            .get("durationMs")
            .and_then(|v| v.as_f64())
            .map(|ms| ms / 1000.0)
            .unwrap_or(0.0);
        let is_explicit = raw
            .get("explicit")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| raw.get("contentWarning").and_then(|v| v.as_str()) == Some("explicit"));
        let disc_number = first_album
            .and_then(|a| a.pointer("/trackPosition/volume"))
            .and_then(|v| v.as_i64())
            .map(|n| n.max(1));
        let track_position = first_album
            .and_then(|a| a.pointer("/trackPosition/index"))
            .and_then(|v| v.as_i64())
            .map(|n| n.max(0));

        let genre = first_album
            .and_then(|a| a.get("genre"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let likes_count = first_album
            .and_then(|a| a.get("likesCount"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let loudness_lufs = raw.pointer("/r128/i").and_then(|v| v.as_f64());
        let has_lyrics = raw
            .get("lyricsAvailable")
            .and_then(|v| v.as_bool())
            .or_else(|| {
                let sync = raw
                    .pointer("/lyricsInfo/hasAvailableSyncLyrics")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let text = raw
                    .pointer("/lyricsInfo/hasAvailableTextLyrics")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                Some(sync || text)
            });
        let release_year = first_album
            .and_then(|a| a.get("year"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let available = raw
            .get("available")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        if raw_id > 0 {
            if self.track_meta.len() > 10000 {
                self.track_meta.clear();
            }
            self.track_meta.insert(
                id.clone(),
                TrackMeta {
                    language: raw.get("language").or_else(|| raw.pointer("/lyricsInfo/language"))
                        .and_then(Value::as_str).map(|s| s.to_ascii_lowercase()),
                    genre: genre.clone(),
                    likes_count,
                    loudness_lufs,
                    has_lyrics,
                    release_year,
                    available,
                },
            );
            if likes_count > 0 {
                if self.track_ranks.len() > 10000 {
                    self.track_ranks.clear();
                }
                self.track_ranks.insert(id.clone(), likes_count * 120);
            }
            if !genre.is_empty() && primary_artist_id > 0 {
                let mut entry = self.artist_genres.entry(primary_artist_id).or_default();
                if !entry.contains(&genre) && entry.len() < 8 {
                    entry.push(genre);
                }
            }
        }

        let ver = classify_version(&title);
        Track {
            id,
            source: "yandex".to_string(),
            deezer_id: 0,
            title,
            artist: primary_artist,
            artist_id: primary_artist_id,
            contributors,
            album: album_title,
            album_id: encode_ym_id(album_raw_id),
            duration_sec,
            cover_url,
            isrc: String::new(),
            is_explicit,
            source_url: format!("https://music.yandex.ru/track/{raw_id}"),
            disc_number,
            track_position,
            source_label: Some("Яндекс Музыка".into()),
            release_tier: Some("official".into()),
            version_tag: ver.as_tag().map(|s| s.to_string()),
            playable: Some(true),
            ..Default::default()
        }
    }

    pub fn normalize_itunes_track(&self, raw: &Value) -> Track {
        let raw_id = raw.get("trackId").and_then(|v| v.as_i64()).unwrap_or(0);
        let id = format!("it:{raw_id}");
        let artist_raw_id = raw.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0);
        let artist_name = raw
            .get("artistName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let album_raw_id = raw.get("collectionId").and_then(|v| v.as_i64()).unwrap_or(0);
        let cover_url = raw
            .get("artworkUrl100")
            .and_then(|v| v.as_str())
            .map(|u| itunes_artwork_url(u, "600x600bb"))
            .unwrap_or_default();
        let genre = raw
            .get("primaryGenreName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let release_year = raw
            .get("releaseDate")
            .and_then(|v| v.as_str())
            .and_then(|s| s.get(0..4))
            .and_then(|y| y.parse::<i64>().ok())
            .unwrap_or(0);
        if raw_id > 0 && !genre.is_empty() {
            self.track_meta.insert(
                id.clone(),
                TrackMeta {
                    language: None,
                    genre,
                    likes_count: 0,
                    loudness_lufs: None,
                    has_lyrics: None,
                    release_year,
                    available: true,
                },
            );
        }
        let title = raw
            .get("trackName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let ver = classify_version(&title);
        Track {
            id,
            source: "itunes".to_string(),
            deezer_id: 0,
            title,
            artist: artist_name.clone(),
            artist_id: encode_itunes_id(artist_raw_id),
            contributors: if !artist_name.is_empty() {
                vec![Contributor {
                    id: encode_itunes_id(artist_raw_id),
                    name: artist_name,
                }]
            } else {
                vec![]
            },
            album: raw
                .get("collectionName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            album_id: encode_itunes_id(album_raw_id),
            duration_sec: raw
                .get("trackTimeMillis")
                .and_then(|v| v.as_f64())
                .map(|ms| ms / 1000.0)
                .unwrap_or(0.0),
            cover_url,
            isrc: String::new(),
            is_explicit: raw.get("trackExplicitness").and_then(|v| v.as_str()) == Some("explicit"),
            source_url: raw
                .get("trackViewUrl")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            disc_number: raw.get("discNumber").and_then(|v| v.as_i64()),
            track_position: raw.get("trackNumber").and_then(|v| v.as_i64()),
            source_label: Some("Apple Music".into()),
            release_tier: Some("official".into()),
            version_tag: ver.as_tag().map(|s| s.to_string()),
            playable: Some(true),
            ..Default::default()
        }
    }

    pub fn normalize_itunes_album(raw: &Value) -> CatalogAlbum {
        let raw_id = raw.get("collectionId").and_then(|v| v.as_i64()).unwrap_or(0);
        let artist_raw_id = raw.get("artistId").and_then(|v| v.as_i64()).unwrap_or(0);
        let cover_url = raw
            .get("artworkUrl100")
            .and_then(|v| v.as_str())
            .map(|u| itunes_artwork_url(u, "600x600bb"))
            .unwrap_or_default();
        let release_date = raw
            .get("releaseDate")
            .and_then(|v| v.as_str())
            .and_then(|s| s.get(0..10))
            .unwrap_or("")
            .to_string();
        let nb_tracks = raw.get("trackCount").and_then(|v| v.as_i64()).unwrap_or(0);
        let record_type = if nb_tracks <= 3 { "single" } else { "album" }.to_string();
        CatalogAlbum {
            id: encode_itunes_id(raw_id),
            title: raw
                .get("collectionName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            artist: raw
                .get("artistName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            artist_id: encode_itunes_id(artist_raw_id),
            cover_url,
            release_date,
            nb_tracks,
            record_type,
            link: raw
                .get("collectionViewUrl")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            source: Some("itunes".into()),
            source_label: Some("Apple Music".into()),
            native_id: (raw_id > 0).then(|| raw_id.to_string()),
        }
    }

    pub async fn fetch_yandex(&self, endpoint: impl Into<String>) -> Result<Value> {
        let ep = endpoint.into();
        let url = format!("{YANDEX_API_BASE}{ep}");
        {
            let mut cache = self.cache.lock();
            if let Some((val, exp)) = cache.get(&url) {
                if now_ms() < *exp {
                    return Ok(val.clone());
                }
                cache.remove(&url);
            }
        }
        let _permit = self.yandex_sem.acquire().await?;
        let res = self
            .client
            .get(&url)
            .header("User-Agent", "Yandex-Music-API")
            .header("Accept", "application/json")
            .header("Accept-Language", "ru")
            .timeout(Duration::from_secs(6))
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!("Yandex Music HTTP {}", res.status().as_u16()));
        }
        let data: Value = res.json().await?;
        if data.get("result").is_none() {
            return Err(anyhow!("Yandex Music empty result"));
        }
        self.put_cache(url, data.clone());
        Ok(data)
    }

    pub async fn fetch_itunes(&self, endpoint: impl Into<String>) -> Result<Value> {
        let ep = endpoint.into();
        let url = format!("{ITUNES_API_BASE}{ep}");
        {
            let mut cache = self.cache.lock();
            if let Some((val, exp)) = cache.get(&url) {
                if now_ms() < *exp {
                    return Ok(val.clone());
                }
                cache.remove(&url);
            }
        }
        let _permit = self.itunes_sem.acquire().await?;
        let res = self
            .client
            .get(&url)
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(6))
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!("iTunes HTTP {}", res.status().as_u16()));
        }
        let data: Value = res.json().await?;
        self.put_cache(url, data.clone());
        Ok(data)
    }

    fn put_cache(&self, url: String, data: Value) {
        let mut cache = self.cache.lock();
        if cache.len() >= CACHE_MAX_ENTRIES {
            let now = now_ms();
            cache.retain(|_, (_, exp)| *exp > now);
            if cache.len() >= CACHE_MAX_ENTRIES {
                if let Some(k) = cache.keys().next().cloned() {
                    cache.remove(&k);
                }
            }
        }
        cache.insert(url, (data, now_ms() + CACHE_TTL_MS));
    }

    /// Only return an unambiguous exact match from the current search.
    pub async fn resolve_ym_artist_id(&self, name: &str) -> Option<(i64, String, Vec<String>)> {
        let trimmed = name.trim();
        let target_key = artist_key(trimmed);
        if target_key.is_empty() {
            return None;
        }
        let data = self
            .fetch_yandex(format!(
                "/search?type=artist&text={}&page=0",
                urlencoding::encode(trimmed)
            ))
            .await
            .ok()?;
        let arr = data.pointer("/result/artists/results")?.as_array()?;
        let mut matches = arr.iter().map(|item| self.normalize_yandex_artist(item))
            .filter(|a| artist_key(&a.name) == target_key);
        let artist = matches.next()?;
        if matches.any(|a| a.id != artist.id) { return None; }
        Some((decode_ym_id(artist.id)?, artist.name, self.get_artist_genres(artist.id)))
    }

    pub fn remember_served_wave_ids(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let now = now_ms();
        let ttl = 20 * 60 * 1000;
        let mut ring = self.recent_wave_served.lock();
        ring.retain(|(_, ts)| now - *ts < ttl);
        for id in ids {
            if !id.is_empty() {
                ring.push((id.clone(), now));
            }
        }
        if ring.len() > 240 {
            let excess = ring.len() - 240;
            ring.drain(0..excess);
        }
    }

    pub fn get_recently_served_wave_ids(&self) -> Vec<String> {
        let now = now_ms();
        let ttl = 20 * 60 * 1000;
        let mut ring = self.recent_wave_served.lock();
        ring.retain(|(_, ts)| now - *ts < ttl);
        ring.iter().map(|(id, _)| id.clone()).collect()
    }

    pub async fn get_related_artists_list(&self, artist_id: &str) -> Result<Value> {
        let id: i64 = artist_id
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| anyhow!("Invalid artist id"))?;
        let artists = self.fetch_artist_related_any(id, 12).await;
        Ok(json!({ "artists": artists }))
    }

    fn remember_rank(&self, raw: &Value) {
        let id = raw.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let rank = raw.get("rank").and_then(|v| v.as_i64()).unwrap_or(0);
        if id > 0 && rank > 0 {
            if self.track_ranks.len() > 4000 {
                self.track_ranks.clear();
            }
            self.track_ranks.insert(format!("dz:{id}"), rank);
        }
    }

    fn get_track_rank(&self, track: &Track) -> i64 {
        self.track_ranks
            .get(&track.id)
            .map(|r| *r)
            .unwrap_or(0)
    }

    pub fn normalize_deezer_track(&self, raw: &Value) -> Track {
        self.remember_rank(raw);
        let id_num = raw.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let artist_name = raw
            .pointer("/artist/name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let artist_id = raw.pointer("/artist/id").and_then(|v| v.as_i64()).unwrap_or(0);
        let contributors = if let Some(arr) = raw.get("contributors").and_then(|v| v.as_array()) {
            arr.iter()
                .filter_map(|c| {
                    let name = c.get("name")?.as_str()?.to_string();
                    if name.is_empty() {
                        None
                    } else {
                        Some(Contributor {
                            id: c.get("id").and_then(|v| v.as_i64()).unwrap_or(0),
                            name,
                        })
                    }
                })
                .collect()
        } else if !artist_name.is_empty() {
            vec![Contributor {
                id: artist_id,
                name: artist_name.clone(),
            }]
        } else {
            vec![]
        };

        let cover_url = [
            "/album/cover_xl",
            "/album/cover_big",
            "/album/cover_medium",
            "/album/cover",
            "/artist/picture_xl",
            "/artist/picture_big",
            "/artist/picture_medium",
        ]
        .iter()
        .find_map(|p| raw.pointer(p).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()))
        .unwrap_or("")
        .to_string();

        let disc_number = raw
            .get("disk_number")
            .or_else(|| raw.get("disc_number"))
            .and_then(|v| v.as_i64())
            .map(|n| n.max(1));
        let track_position = raw
            .get("track_position")
            .and_then(|v| v.as_i64())
            .map(|n| n.max(0));

        Track {
            id: format!("dz:{id_num}"),
            source: "deezer".to_string(),
            deezer_id: id_num,
            title: raw
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            artist: artist_name,
            artist_id,
            contributors,
            album: raw
                .pointer("/album/title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            album_id: raw.pointer("/album/id").and_then(|v| v.as_i64()).unwrap_or(0),
            duration_sec: raw.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0),
            cover_url,
            isrc: raw
                .get("isrc")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            is_explicit: raw
                .get("explicit_lyrics")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            source_url: raw
                .get("link")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("https://www.deezer.com/track/{id_num}")),
            disc_number,
            track_position,
            ..Default::default()
        }
    }

    fn normalize_deezer_artist(raw: &Value) -> CatalogArtist {
        let id = raw.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let picture_url = ["picture_xl", "picture_big", "picture_medium", "picture"]
            .iter()
            .find_map(|k| raw.get(*k).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()))
            .unwrap_or("")
            .to_string();
        CatalogArtist {
            id,
            name: raw
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            picture_url,
            nb_fan: raw.get("nb_fan").and_then(|v| v.as_i64()).unwrap_or(0),
            nb_album: raw.get("nb_album").and_then(|v| v.as_i64()).unwrap_or(0),
            link: raw
                .get("link")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("https://www.deezer.com/artist/{id}")),
            source: Some("deezer".into()),
            source_label: Some("Deezer".into()),
            monthly_listeners: None,
            monthly_listeners_label: None,
            monthly_listeners_source: None,
            verified: None,
            native_id: (id > 0).then(|| id.to_string()),
            followers_count: None,
        }
    }

    fn normalize_deezer_album(raw: &Value) -> CatalogAlbum {
        let id = raw.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let cover_url = ["cover_xl", "cover_big", "cover_medium", "cover"]
            .iter()
            .find_map(|k| raw.get(*k).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()))
            .unwrap_or("")
            .to_string();
        CatalogAlbum {
            id,
            title: raw
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            artist: raw
                .pointer("/artist/name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            artist_id: raw.pointer("/artist/id").and_then(|v| v.as_i64()).unwrap_or(0),
            cover_url,
            release_date: raw
                .get("release_date")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            nb_tracks: raw.get("nb_tracks").and_then(|v| v.as_i64()).unwrap_or(0),
            record_type: raw
                .get("record_type")
                .and_then(|v| v.as_str())
                .unwrap_or("album")
                .to_string(),
            link: raw
                .get("link")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("https://www.deezer.com/album/{id}")),
            source: Some("deezer".into()),
            source_label: Some("Deezer".into()),
            native_id: (id > 0).then(|| id.to_string()),
        }
    }

    fn normalize_deezer_playlist(raw: &Value) -> CatalogPlaylist {
        let id = raw.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let cover_url = ["picture_xl", "picture_big", "picture_medium", "picture"]
            .iter()
            .find_map(|k| raw.get(*k).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()))
            .unwrap_or("")
            .to_string();
        let nb_tracks = raw
            .get("nb_tracks")
            .and_then(|v| v.as_i64())
            .or_else(|| {
                raw.pointer("/tracks/data")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len() as i64)
            })
            .unwrap_or(0);
        CatalogPlaylist {
            id: json!(id),
            title: raw
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            description: raw
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            creator: raw
                .pointer("/user/name")
                .or_else(|| raw.pointer("/creator/name"))
                .and_then(|v| v.as_str())
                .unwrap_or("Подборка")
                .to_string(),
            nb_tracks,
            cover_url,
            link: raw
                .get("link")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("https://www.deezer.com/playlist/{id}")),
        }
    }

    pub async fn fetch_deezer(&self, endpoint: impl Into<String>) -> Result<Value> {
        let ep = endpoint.into();
        let Some(base) = DEEZER_API_BASE else {
            if ep.starts_with("/search/") || ep.contains("/related?") || ep.contains("/top?") {
                return Ok(json!({ "data": [], "total": 0 }));
            }
            return Err(anyhow!("Доступны только данные из локальной медиатеки"));
        };
        let url = format!("{base}{ep}");
        {
            let mut cache = self.cache.lock();
            if let Some((val, exp)) = cache.get(&url) {
                if now_ms() < *exp {
                    return Ok(val.clone());
                }
                cache.remove(&url);
            }
        }

        let _permit = self.semaphore.acquire().await?;
        for attempt in 0..2 {
            let res = self
                .client
                .get(&url)
                .header("Accept", "application/json")
                .header("Accept-Language", "ru-RU,ru;q=0.9,en;q=0.5")
                .timeout(Duration::from_secs(8))
                .send()
                .await?;
            if !res.status().is_success() {
                return Err(anyhow!("Deezer API HTTP {}", res.status().as_u16()));
            }
            let data: Value = res.json().await?;
            if let Some(err) = data.get("error") {
                let code = err.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
                if code == 4 && attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    continue;
                }
                let msg = err
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Deezer API error");
                return Err(anyhow!("{msg}"));
            }
            let mut cache = self.cache.lock();
            if cache.len() >= CACHE_MAX_ENTRIES {
                let now = now_ms();
                cache.retain(|_, (_, exp)| *exp > now);
                if cache.len() >= CACHE_MAX_ENTRIES {
                    if let Some(k) = cache.keys().next().cloned() {
                        cache.remove(&k);
                    }
                }
            }
            cache.insert(url, (data.clone(), now_ms() + CACHE_TTL_MS));
            return Ok(data);
        }
        Ok(json!({ "data": [] }))
    }

    pub async fn fetch_artist_top_tracks(&self, artist_id: i64, limit: usize) -> Vec<Value> {
        if artist_id <= 0 {
            return vec![];
        }
        if let Some(ym_id) = decode_ym_id(artist_id) {
            if let Ok(res) = self
                .fetch_yandex(format!("/artists/{ym_id}/tracks?page=0&page-size={}", limit.max(10)))
                .await
            {
                return res
                    .pointer("/result/tracks")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().take(limit).cloned().collect())
                    .unwrap_or_default();
            }
            return vec![];
        }
        if let Some(sc_id) = decode_sc_id(artist_id) {
            if let Ok(res) = soundcloud::fetch_user_tracks(&self.client, sc_id, limit.max(10)).await
            {
                return res
                    .get("collection")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().take(limit).cloned().collect())
                    .unwrap_or_default();
            }
            return vec![];
        }
        if is_ytm_id(artist_id) {
            if let Some(bid) = self.resolve_ytm_native_id("artist", artist_id) {
                if let Ok(val) =
                    catalog_providers::fetch_ytmusic_artist(&self.client, self, &bid, artist_id)
                        .await
                {
                    return val
                        .get("topTracks")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().take(limit).cloned().collect())
                        .unwrap_or_default();
                }
            }
            return vec![];
        }
        vec![]
    }

    pub fn normalize_any_track(&self, raw: &Value) -> Track {
        if raw.get("source").and_then(Value::as_str).is_some()
            && raw.get("id").and_then(Value::as_str).is_some()
        {
            if let Ok(t) = serde_json::from_value::<Track>(raw.clone()) {
                return t;
            }
        }
        if raw.get("durationMs").is_some() || raw.get("albums").is_some() {
            self.normalize_yandex_track(raw)
        } else if raw.get("permalink_url").is_some() && raw.get("user").is_some() {
            catalog_providers::normalize_sc_track(raw).unwrap_or_default()
        } else if raw.get("trackId").is_some() {
            self.normalize_itunes_track(raw)
        } else {
            self.normalize_deezer_track(raw)
        }
    }

    pub fn normalize_any_artist(&self, raw: &Value) -> CatalogArtist {
        if raw.get("cover").is_some() || raw.get("counts").is_some() {
            self.normalize_yandex_artist(raw)
        } else if raw.get("username").is_some() && raw.get("permalink_url").is_some() {
            catalog_providers::normalize_sc_artist(raw).unwrap_or_default()
        } else {
            Self::normalize_deezer_artist(raw)
        }
    }

    async fn fetch_artist_related_any(&self, artist_id: i64, limit: usize) -> Vec<CatalogArtist> {
        if let Some(ym_id) = decode_ym_id(artist_id) {
            if let Ok(val) = self.fetch_yandex(format!("/artists/{ym_id}/brief-info")).await {
                return val
                    .pointer("/result/similarArtists")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|r| self.normalize_yandex_artist(r))
                            .filter(|a| a.id > 0 && !a.name.is_empty())
                            .take(limit)
                            .collect()
                    })
                    .unwrap_or_default();
            }
            return vec![];
        }
        if is_ytm_id(artist_id) {
            if let Some(bid) = self.resolve_ytm_native_id("artist", artist_id) {
                if let Ok(val) =
                    catalog_providers::fetch_ytmusic_artist(&self.client, self, &bid, artist_id)
                        .await
                {
                    return val
                        .get("related")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| serde_json::from_value::<CatalogArtist>(v.clone()).ok())
                                .take(limit)
                                .collect()
                        })
                        .unwrap_or_default();
                }
            }
            return vec![];
        }
        vec![]
    }

    async fn fetch_artist_albums_any(&self, artist_id: i64, limit: usize) -> Vec<CatalogAlbum> {
        if let Some(ym_id) = decode_ym_id(artist_id) {
            if let Ok(val) = self
                .fetch_yandex(format!(
                    "/artists/{ym_id}/direct-albums?page=0&page-size={limit}&sort-by=year"
                ))
                .await
            {
                return val
                    .pointer("/result/albums")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|r| self.normalize_yandex_album(r))
                            .filter(|a| a.id > 0 && !a.title.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
            }
            return vec![];
        }
        if is_ytm_id(artist_id) {
            if let Some(bid) = self.resolve_ytm_native_id("artist", artist_id) {
                if let Ok(val) =
                    catalog_providers::fetch_ytmusic_artist(&self.client, self, &bid, artist_id)
                        .await
                {
                    return val
                        .get("albums")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| serde_json::from_value::<CatalogAlbum>(v.clone()).ok())
                                .take(limit)
                                .collect()
                        })
                        .unwrap_or_default();
                }
            }
            return vec![];
        }
        vec![]
    }

    async fn fetch_artist_detail_any(&self, artist_id: i64) -> Option<CatalogArtist> {
        if let Some(ym_id) = decode_ym_id(artist_id) {
            let val = self
                .fetch_yandex(format!("/artists/{ym_id}/brief-info"))
                .await
                .ok()?;
            let raw = val.pointer("/result/artist")?;
            return Some(self.normalize_yandex_artist(raw));
        }
        if let Some(sc_id) = decode_sc_id(artist_id) {
            let raw = soundcloud::fetch_user(&self.client, sc_id).await.ok()?;
            return catalog_providers::normalize_sc_artist(&raw);
        }
        if is_ytm_id(artist_id) {
            let bid = self.resolve_ytm_native_id("artist", artist_id)?;
            let val = catalog_providers::fetch_ytmusic_artist(&self.client, self, &bid, artist_id)
                .await
                .ok()?;
            return serde_json::from_value::<CatalogArtist>(val.get("artist")?.clone()).ok();
        }
        None
    }

    fn score_artist(artist: &CatalogArtist, forms: &[QueryForm], query_is_ru: bool) -> f64 {
        let name_score = field_match_score(forms, &artist.name, 1.15);
        let fan_prior = (1.0 + artist.nb_fan.max(0) as f64).log10() * 5.2;
        let ru_boost = if RU_INDEX.1.contains(&artist.id) {
            14.0
        } else if query_is_ru && has_cyrillic(&artist.name) {
            10.0
        } else {
            0.0
        };
        name_score + fan_prior + ru_boost
    }

    fn score_track(
        &self,
        track: &Track,
        forms: &[QueryForm],
        query_lower: &str,
        query_is_ru: bool,
        matched_artist_id: i64,
    ) -> f64 {
        let title_score = field_match_score(forms, &track.title, 1.15);
        let artist_names = if !track.contributors.is_empty() {
            track
                .contributors
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            track.artist.clone()
        };
        let artist_score = field_match_score(forms, &artist_names, 1.0);
        let combined = field_match_score(forms, &format!("{artist_names} {}", track.title), 1.08);
        let rev_combined =
            field_match_score(forms, &format!("{} {artist_names}", track.title), 1.04);
        let album_score = field_match_score(forms, &track.album, 0.45);

        let mut text_score = title_score
            .max(artist_score)
            .max(combined)
            .max(rev_combined)
            .max(album_score);
        if title_score >= 25.0 && artist_score >= 25.0 {
            text_score += 28.0;
        }
        if matched_artist_id > 0
            && (track.artist_id == matched_artist_id
                || track.contributors.iter().any(|c| c.id == matched_artist_id))
        {
            text_score += 32.0;
        }
        let rank_prior = (1.0 + self.get_track_rank(track) as f64).log10() * 2.8;
        let ru_artist = RU_INDEX.1.contains(&track.artist_id)
            || track.contributors.iter().any(|c| RU_INDEX.1.contains(&c.id));
        let ru_boost = if ru_artist { 10.0 } else { 0.0 }
            + if query_is_ru && (has_cyrillic(&track.title) || has_cyrillic(&track.artist)) {
                9.0
            } else {
                0.0
            };
        text_score + rank_prior + ru_boost + noise_penalty(&track.title, query_lower)
    }

    fn score_album(
        album: &CatalogAlbum,
        forms: &[QueryForm],
        query_is_ru: bool,
        matched_artist_id: i64,
    ) -> f64 {
        let title_score = field_match_score(forms, &album.title, 1.1);
        let artist_score = field_match_score(forms, &album.artist, 0.95);
        let combined = field_match_score(forms, &format!("{} {}", album.artist, album.title), 1.05);
        let mut score = title_score.max(artist_score).max(combined);
        if title_score >= 25.0 && artist_score >= 25.0 {
            score += 22.0;
        }
        if matched_artist_id > 0 && album.artist_id == matched_artist_id {
            score += 26.0;
        }
        let ru_boost = if RU_INDEX.1.contains(&album.artist_id) {
            8.0
        } else {
            0.0
        } + if query_is_ru && (has_cyrillic(&album.title) || has_cyrillic(&album.artist)) {
            8.0
        } else {
            0.0
        };
        score + ru_boost
    }

    fn pick_top_result(
        query: &str,
        tracks: &[Track],
        artists: &[CatalogArtist],
        albums: &[CatalogAlbum],
    ) -> Option<Value> {
        let forms = build_query_forms(query);
        let query_lower = query.to_lowercase();
        let mut candidates: Vec<(f64, Value)> = Vec::new();
        if let Some(a) = artists.first() {
            let exact = forms
                .iter()
                .any(|f| !f.key.is_empty() && f.key == artist_key(&a.name));
            let base = if exact {
                135.0
            } else {
                field_match_score(&forms, &a.name, 1.15)
            };
            let fan_bonus = ((1.0 + a.nb_fan.max(0) as f64).log10() * 3.5).min(20.0);
            candidates.push((
                base + fan_bonus + 6.0,
                json!({ "kind": "artist", "item": a }),
            ));
        }
        if let Some(t) = tracks.first() {
            let title_s = field_match_score(&forms, &t.title, 1.18);
            let comb_s = field_match_score(&forms, &format!("{} {}", t.artist, t.title), 1.12);
            let s = title_s.max(comb_s) + noise_penalty(&t.title, &query_lower);
            candidates.push((s + 4.0, json!({ "kind": "track", "item": t })));
        }
        if let Some(al) = albums.first() {
            let s = field_match_score(&forms, &al.title, 1.05).max(field_match_score(
                &forms,
                &format!("{} {}", al.artist, al.title),
                1.0,
            ));
            candidates.push((s + 2.0, json!({ "kind": "album", "item": al })));
        }
        candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
        candidates.into_iter().next().map(|(_, v)| v)
    }

    #[allow(dead_code)]
    async fn search_exact(
        &self,
        query: &str,
        kind: &str,
    ) -> Result<(Vec<Track>, Vec<CatalogArtist>, Vec<CatalogAlbum>)> {
        let q = query.trim();
        if q.is_empty() {
            return Ok((vec![], vec![], vec![]));
        }
        let encoded = urlencoding::encode(q);
        let k = kind.to_lowercase();
        let want_t = matches!(k.as_str(), "all" | "tracks" | "track");
        let want_a = matches!(k.as_str(), "all" | "artists" | "artist");
        let want_al = matches!(k.as_str(), "all" | "albums" | "album");

        let (t_res, a_res, al_res) = tokio::join!(
            async {
                if want_t {
                    self.fetch_deezer(&format!("/search/track?q={encoded}&limit=25"))
                        .await
                } else {
                    Ok(json!({ "data": [] }))
                }
            },
            async {
                if want_a {
                    self.fetch_deezer(&format!("/search/artist?q={encoded}&limit=12"))
                        .await
                } else {
                    Ok(json!({ "data": [] }))
                }
            },
            async {
                if want_al {
                    self.fetch_deezer(&format!("/search/album?q={encoded}&limit=12"))
                        .await
                } else {
                    Ok(json!({ "data": [] }))
                }
            }
        );

        if t_res.is_err() && a_res.is_err() && al_res.is_err() {
            return Err(t_res.unwrap_err());
        }

        let tracks = t_res
            .ok()
            .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
            .map(|a| a.iter().map(|r| self.normalize_deezer_track(r)).collect())
            .unwrap_or_default();
        let artists = a_res
            .ok()
            .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
            .map(|a| a.iter().map(Self::normalize_deezer_artist).collect())
            .unwrap_or_default();
        let albums = al_res
            .ok()
            .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
            .map(|a| a.iter().map(Self::normalize_deezer_album).collect())
            .unwrap_or_default();

        Ok((tracks, artists, albums))
    }

    async fn search_yandex_all(
        &self,
        q: &str,
        kind: &str,
    ) -> Result<(Vec<Track>, Vec<CatalogArtist>, Vec<CatalogAlbum>, bool)> {
        let encoded = urlencoding::encode(q.trim());
        let data = tokio::time::timeout(
            Duration::from_millis(4500),
            self.fetch_yandex(format!("/search?type=all&text={encoded}&page=0")),
        )
        .await
        .map_err(|_| anyhow!("timeout"))??;
        let k = kind.to_lowercase();
        let want_t = matches!(k.as_str(), "all" | "tracks" | "track");
        let want_a = matches!(k.as_str(), "all" | "artists" | "artist");
        let want_al = matches!(k.as_str(), "all" | "albums" | "album");

        let mut has_more_tracks = false;
        let tracks = if want_t {
            let total = data
                .pointer("/result/tracks/total")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            data.pointer("/result/tracks/results")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    has_more_tracks = total > arr.len() as u64 || arr.len() >= 20;
                    arr.iter()
                        .filter(|r| {
                            r.get("type").and_then(|t| t.as_str()).unwrap_or("music") == "music"
                        })
                        .map(|r| self.normalize_yandex_track(r))
                        .filter(|t| !t.title.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        } else {
            vec![]
        };
        let artists = if want_a {
            let mut list: Vec<CatalogArtist> = Vec::new();
            let mut seen_a = HashSet::new();
            if data.pointer("/result/best/type").and_then(Value::as_str) == Some("artist") {
                if let Some(best_raw) = data.pointer("/result/best/result") {
                    let best_a = self.normalize_yandex_artist(best_raw);
                    if best_a.id > 0 && !best_a.name.is_empty() && seen_a.insert(best_a.id) {
                        list.push(best_a);
                    }
                }
            }
            if let Some(arr) = data.pointer("/result/artists/results").and_then(|v| v.as_array()) {
                for r in arr {
                    let a = self.normalize_yandex_artist(r);
                    if a.id > 0 && !a.name.is_empty() && seen_a.insert(a.id) {
                        list.push(a);
                    }
                }
            }
            list
        } else {
            vec![]
        };
        let albums = if want_al {
            data.pointer("/result/albums/results")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|r| self.normalize_yandex_album(r))
                        .filter(|a| !a.title.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        } else {
            vec![]
        };
        Ok((tracks, artists, albums, has_more_tracks))
    }

    async fn search_itunes_supplement(
        &self,
        q: &str,
        kind: &str,
    ) -> (Vec<Track>, Vec<CatalogAlbum>, &'static str) {
        let encoded = urlencoding::encode(q.trim());
        let k = kind.to_lowercase();
        let want_t = matches!(k.as_str(), "all" | "tracks" | "track");
        let want_al = matches!(k.as_str(), "all" | "albums" | "album");

        let (t_res, al_res) = tokio::join!(
            async {
                if want_t {
                    tokio::time::timeout(
                        Duration::from_millis(4500),
                        self.fetch_itunes(format!(
                            "/search?term={encoded}&country=KZ&entity=song&limit=14"
                        )),
                    )
                    .await
                    .map_err(|_| anyhow!("timeout"))
                    .and_then(|r| r)
                } else {
                    Ok(json!({ "results": [] }))
                }
            },
            async {
                if want_al {
                    tokio::time::timeout(
                        Duration::from_millis(4500),
                        self.fetch_itunes(format!(
                            "/search?term={encoded}&country=KZ&entity=album&limit=10"
                        )),
                    )
                    .await
                    .map_err(|_| anyhow!("timeout"))
                    .and_then(|r| r)
                } else {
                    Ok(json!({ "results": [] }))
                }
            }
        );

        let any_ok = t_res.is_ok() || al_res.is_ok();
        let any_timeout = t_res
            .as_ref()
            .err()
            .is_some_and(|e| e.to_string().contains("timeout"))
            || al_res
                .as_ref()
                .err()
                .is_some_and(|e| e.to_string().contains("timeout"));

        let tracks: Vec<Track> = t_res
            .ok()
            .and_then(|v| v.get("results").and_then(|r| r.as_array()).cloned())
            .map(|arr| {
                arr.iter()
                    .filter(|r| r.get("wrapperType").and_then(|w| w.as_str()) == Some("track"))
                    .map(|r| self.normalize_itunes_track(r))
                    .filter(|t| !t.title.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let albums: Vec<CatalogAlbum> = al_res
            .ok()
            .and_then(|v| v.get("results").and_then(|r| r.as_array()).cloned())
            .map(|arr| {
                arr.iter()
                    .filter(|r| r.get("wrapperType").and_then(|w| w.as_str()) == Some("collection"))
                    .map(Self::normalize_itunes_album)
                    .filter(|a| !a.title.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let status = if !any_ok {
            if any_timeout {
                "timeout"
            } else {
                "error"
            }
        } else if tracks.is_empty() && albums.is_empty() {
            "empty"
        } else {
            "ok"
        };
        (tracks, albums, status)
    }

    async fn search_variants_with_providers(
        &self,
        query: &str,
        kind: &str,
        providers: CatalogProviders,
    ) -> Result<(
        Vec<Track>,
        Vec<Track>,
        Vec<CatalogArtist>,
        Vec<CatalogAlbum>,
        Value,
        bool,
    )> {
        let q = query.trim();
        if q.is_empty() {
            return Ok((vec![], vec![], vec![], vec![], json!({}), false));
        }
        let alias = resolve_alias(q);
        let search_q = if !alias.is_empty() && alias != q {
            alias.as_str()
        } else {
            q
        };

        let ym_fut = async {
            if !providers.yandex {
                return (None, None, "disabled");
            }
            let (p1, p2) = tokio::join!(
                self.search_yandex_all(q, kind),
                async {
                    if search_q != q {
                        self.search_yandex_all(search_q, kind).await.ok()
                    } else {
                        None
                    }
                }
            );
            let status = match (&p1, &p2) {
                (Ok((t, a, al, _)), _) if !t.is_empty() || !a.is_empty() || !al.is_empty() => "ok",
                (_, Some((t, a, al, _))) if !t.is_empty() || !a.is_empty() || !al.is_empty() => "ok",
                (Ok(_), _) | (_, Some(_)) => "empty",
                (Err(e), None) if e.to_string().contains("timeout") => "timeout",
                (Err(_), None) => "error",
            };
            (p1.ok(), p2, status)
        };

        let ytm_fut = async {
            if !providers.ytmusic {
                return ProviderSearchResult {
                    status: "disabled",
                    ..Default::default()
                };
            }
            catalog_providers::search_ytmusic(&self.client, self, search_q, kind, 0).await
        };

        let it_fut = async {
            if !providers.itunes {
                return (vec![], vec![], "disabled");
            }
            self.search_itunes_supplement(search_q, kind).await
        };

        let sc_fut = async {
            if !providers.soundcloud {
                return ProviderSearchResult {
                    status: "disabled",
                    ..Default::default()
                };
            }
            catalog_providers::search_soundcloud(&self.client, search_q, kind, 0).await
        };

        let ((ym_primary, ym_alias, ym_status), ytm_res, (it_tracks, it_albums, it_status), sc_res) =
            tokio::join!(ym_fut, ytm_fut, it_fut, sc_fut);

        let mut track_map: HashMap<String, Track> = HashMap::new();
        let mut unverified_map: HashMap<String, Track> = HashMap::new();
        let mut artist_map: HashMap<i64, CatalogArtist> = HashMap::new();
        let mut album_map: HashMap<i64, CatalogAlbum> = HashMap::new();
        let mut has_more_tracks = ytm_res.has_more_tracks || sc_res.has_more_tracks;

        let ok_any = matches!(ym_status, "ok" | "empty")
            || matches!(ytm_res.status, "ok" | "empty")
            || matches!(it_status, "ok" | "empty")
            || matches!(sc_res.status, "ok" | "empty");

        if let Some((ts, ars, als, more)) = ym_primary {
            has_more_tracks |= more;
            for t in ts {
                track_map.entry(t.id.clone()).or_insert(t);
            }
            for a in ars {
                artist_map.entry(a.id).or_insert(a);
            }
            for al in als {
                album_map.entry(al.id).or_insert(al);
            }
        }
        if let Some((ts, ars, als, more)) = ym_alias {
            has_more_tracks |= more;
            for t in ts {
                track_map.entry(t.id.clone()).or_insert(t);
            }
            for a in ars {
                artist_map.entry(a.id).or_insert(a);
            }
            for al in als {
                album_map.entry(al.id).or_insert(al);
            }
        }

        for t in ytm_res.tracks {
            track_map.entry(t.id.clone()).or_insert(t);
        }
        for t in ytm_res.unverified_tracks {
            unverified_map.entry(t.id.clone()).or_insert(t);
        }
        for a in ytm_res.artists {
            artist_map.entry(a.id).or_insert(a);
        }
        for al in ytm_res.albums {
            album_map.entry(al.id).or_insert(al);
        }

        for t in it_tracks {
            track_map.entry(t.id.clone()).or_insert(t);
        }
        for al in it_albums {
            album_map.entry(al.id).or_insert(al);
        }

        for t in sc_res.tracks {
            track_map.entry(t.id.clone()).or_insert(t);
        }
        for t in sc_res.unverified_tracks {
            unverified_map.entry(t.id.clone()).or_insert(t);
        }
        for a in sc_res.artists {
            artist_map.entry(a.id).or_insert(a);
        }

        let provider_status = json!({
            "yandex": ym_status,
            "ytmusic": ytm_res.status,
            "itunes": it_status,
            "soundcloud": sc_res.status
        });

        if !ok_any {
            return Err(anyhow!("Поиск недоступен во всех выбранных источниках каталога"));
        }

        let forms = build_query_forms(q);
        let query_lower = q.to_lowercase();
        let query_is_ru = has_cyrillic(q) || !resolve_alias(q).is_empty();

        // Collect tracks & albums per artist_id before collapse so we can prove cross-provider
        // artist equivalence from overlapping masters/albums in the same search batch (never by name alone!).
        let mut tracks_by_artist: HashMap<i64, Vec<Track>> = HashMap::new();
        let mut ym_artists_from_tracks: HashMap<String, (i64, String, String)> = HashMap::new();
        for t in track_map.values() {
            if t.artist_id > 0 {
                tracks_by_artist.entry(t.artist_id).or_default().push(t.clone());
                if t.source == "yandex" && !t.artist.is_empty() {
                    let ak = artist_key(&t.artist);
                    if !ak.is_empty() {
                        ym_artists_from_tracks
                            .entry(ak)
                            .or_insert_with(|| (t.artist_id, t.artist.clone(), t.cover_url.clone()));
                    }
                }
            }
            for c in &t.contributors {
                if c.id > 0 && c.id != t.artist_id {
                    tracks_by_artist.entry(c.id).or_default().push(t.clone());
                    if t.source == "yandex" && !c.name.is_empty() {
                        let ak = artist_key(&c.name);
                        if !ak.is_empty() {
                            ym_artists_from_tracks
                                .entry(ak)
                                .or_insert_with(|| (c.id, c.name.clone(), t.cover_url.clone()));
                        }
                    }
                }
            }
        }
        let mut albums_by_artist: HashMap<i64, HashSet<String>> = HashMap::new();
        for al in album_map.values() {
            if al.artist_id > 0 {
                let nt = norm_text(&al.title);
                if nt.len() >= 3 {
                    albums_by_artist.entry(al.artist_id).or_default().insert(nt);
                }
            }
        }

        // If Yandex returned tracks for an artist whose name matches a YTM/SC search artist,
        // and we have overlapping master/album proof or a persisted identity link, surface the Yandex artist!
        if providers.yandex {
            let mut promoted_ym: Vec<CatalogArtist> = Vec::new();
            for a in artist_map.values() {
                if a.source.as_deref() == Some("yandex") {
                    continue;
                }
                let ak = artist_key(&a.name);
                if let Some((ym_enc_id, ym_name, ym_cover)) = ym_artists_from_tracks.get(&ak) {
                    if artist_map.contains_key(ym_enc_id) {
                        continue;
                    }
                    let linked_db = self
                        .artist_service_and_native(a.id)
                        .and_then(|(svc, nid)| self.find_linked_artist_native_id(svc, &nid, "yandex"))
                        .and_then(|ym_str| ym_str.parse::<i64>().ok())
                        .map(encode_ym_id)
                        == Some(*ym_enc_id);
                    let shared_master = tracks_by_artist.get(ym_enc_id).is_some_and(|ym_ts| {
                        tracks_by_artist.get(&a.id).is_some_and(|other_ts| {
                            ym_ts
                                .iter()
                                .any(|yt| other_ts.iter().any(|ot| match_same_master(yt, ot).is_some()))
                        })
                    });
                    if linked_db || shared_master {
                        let raw_ym = decode_ym_id(*ym_enc_id).unwrap_or(0);
                        promoted_ym.push(CatalogArtist {
                            id: *ym_enc_id,
                            name: ym_name.clone(),
                            picture_url: if !a.picture_url.is_empty() {
                                a.picture_url.clone()
                            } else {
                                ym_cover.clone()
                            },
                            nb_fan: 0,
                            nb_album: 0,
                            link: format!("https://music.yandex.ru/artist/{raw_ym}"),
                            source: Some("yandex".into()),
                            source_label: Some("Яндекс Музыка".into()),
                            monthly_listeners: None,
                            monthly_listeners_label: None,
                            monthly_listeners_source: None,
                            verified: None,
                            native_id: (raw_ym > 0).then(|| raw_ym.to_string()),
                            followers_count: None,
                        });
                    }
                }
            }
            for ym_a in promoted_ym {
                artist_map.entry(ym_a.id).or_insert(ym_a);
            }
        }

        let artist_provider_boost = |a: &CatalogArtist| -> f64 {
            match a.source.as_deref() {
                Some("yandex") => 24.0,
                Some("ytmusic") => 14.0,
                Some("soundcloud") => {
                    let base = if a.verified == Some(true) { 9.0 } else { 2.0 };
                    let fol = a.followers_count.unwrap_or(0);
                    let fol_bonus = if fol > 0 {
                        ((1.0 + fol as f64).log10() * 1.1).min(5.5)
                    } else {
                        0.0
                    };
                    base + fol_bonus
                }
                Some("itunes") => 4.0,
                _ => 0.0,
            }
        };

        let mut artists: Vec<CatalogArtist> = artist_map.into_values().collect();
        artists.sort_by(|a, b| {
            let sa = Self::score_artist(a, &forms, query_is_ru) + artist_provider_boost(a);
            let sb = Self::score_artist(b, &forms, query_is_ru) + artist_provider_boost(b);
            sb.total_cmp(&sa)
        });

        // Deduplicate confirmed identical artists across providers (by persisted identity link or
        // overlapping verified tracks/albums in this search batch — NEVER merging namesakes by name alone!).
        let artists_proven_same = |higher: &CatalogArtist, lower: &CatalogArtist| -> bool {
            if higher.source == lower.source {
                return false;
            }
            if self.are_artists_linked_in_db(higher, lower) {
                return true;
            }
            let kh = artist_key(&higher.name);
            let kl = artist_key(&lower.name);
            if kh.is_empty() || kh != kl {
                return false;
            }
            let shared_track = tracks_by_artist.get(&higher.id).is_some_and(|ht| {
                tracks_by_artist.get(&lower.id).is_some_and(|lt| {
                    ht.iter()
                        .any(|a| lt.iter().any(|b| match_same_master(a, b).is_some()))
                })
            });
            if shared_track {
                return true;
            }
            let shared_album = albums_by_artist.get(&higher.id).is_some_and(|ha| {
                albums_by_artist
                    .get(&lower.id)
                    .is_some_and(|la| ha.intersection(la).next().is_some())
            });
            shared_album
        };

        let mut deduped_artists: Vec<CatalogArtist> = Vec::with_capacity(artists.len());
        let mut unverified_sc_per_key: HashMap<String, usize> = HashMap::new();
        for cand in artists {
            let ak = artist_key(&cand.name);
            let proven_dup = deduped_artists
                .iter()
                .any(|existing| artists_proven_same(existing, &cand));
            if proven_dup {
                continue;
            }
            if !ak.is_empty() {
                let major_same_name = deduped_artists.iter().find(|e| {
                    matches!(e.source.as_deref(), Some("yandex" | "ytmusic"))
                        && artist_key(&e.name) == ak
                });
                if let Some(major) = major_same_name {
                    let cand_has_own_tracks = tracks_by_artist
                        .get(&cand.id)
                        .is_some_and(|v| !v.is_empty());
                    let cand_has_own_albums = albums_by_artist
                        .get(&cand.id)
                        .is_some_and(|v| !v.is_empty());
                    let major_has_catalog = tracks_by_artist
                        .get(&major.id)
                        .is_some_and(|v| !v.is_empty())
                        || albums_by_artist
                            .get(&major.id)
                            .is_some_and(|v| !v.is_empty());

                    // Unverified SoundCloud accounts sharing the exact name of an existing Yandex/YTM artist
                    // with zero distinct tracks of their own in search results are duplicate/clone clutter.
                    if cand.source.as_deref() == Some("soundcloud")
                        && cand.verified != Some(true)
                        && !cand_has_own_tracks
                    {
                        continue;
                    }
                    // Secondary uncorroborated YTM channels with zero tracks/albums in the search results
                    // must not duplicate an already-present Yandex primary artist (keep real homonyms with own releases!).
                    if cand.source.as_deref() == Some("ytmusic")
                        && major.source.as_deref() == Some("yandex")
                        && major_has_catalog
                        && !cand_has_own_tracks
                        && !cand_has_own_albums
                    {
                        continue;
                    }
                }
            }
            if cand.source.as_deref() == Some("soundcloud") && cand.verified != Some(true) && !ak.is_empty() {
                let count = unverified_sc_per_key.entry(ak).or_insert(0);
                if *count >= 2 {
                    continue;
                }
                *count += 1;
            }
            deduped_artists.push(cand);
        }
        let mut artists = deduped_artists;

        // Boost tracks for an unambiguous exact artist match on the highest-priority provider
        // (never bias toward one homonym when the primary provider itself has two exact-key matches).
        let matched_artist_id = {
            let exact_matches: Vec<&CatalogArtist> = artists
                .iter()
                .filter(|a| {
                    forms
                        .iter()
                        .any(|f| !f.key.is_empty() && artist_key(&a.name) == f.key)
                })
                .collect();
            let top_source = exact_matches.first().and_then(|a| a.source.as_deref());
            let same_source_count = exact_matches
                .iter()
                .filter(|a| a.source.as_deref() == top_source)
                .count();
            if same_source_count == 1 {
                exact_matches.first().map(|a| a.id).unwrap_or(0)
            } else {
                0
            }
        };
        artists.truncate(18);

        let score_any_track = |t: &Track| -> f64 {
            // Catalog priority: Yandex > YouTube Music > SoundCloud > Apple Music.
            // Audio stream availability does NOT dictate catalog metadata primary!
            let provider_pref = match t.source.as_str() {
                "yandex" => 12.0,
                "youtube" | "ytmusic" => 7.0,
                "soundcloud" => 5.5,
                "itunes" => 4.0,
                _ => 0.0,
            };
            let tier_pref = match t.release_tier.as_deref() {
                Some("official") => 6.0,
                Some("rare") => 2.0,
                Some("unverified") => -10.0,
                _ => 3.0,
            };
            let playable_pref = if t.playable.unwrap_or(true) { 3.0 } else { -6.0 };
            let ym_avail = self
                .track_meta
                .get(&t.id)
                .map(|m| if m.available { 1.0 } else { 0.0 })
                .unwrap_or(0.0);
            self.score_track(t, &forms, &query_lower, query_is_ru, matched_artist_id)
                + provider_pref
                + tier_pref
                + playable_pref
                + ym_avail
                + if t.contributors.len() > 1 { 2.0 } else { 0.0 }
        };

        let mut tracks: Vec<Track> = track_map.into_values().collect();
        tracks.sort_by(|a, b| score_any_track(b).total_cmp(&score_any_track(a)));
        let tracks: Vec<Track> = collapse_same_master_tracks(tracks)
            .into_iter()
            .take(40)
            .collect();

        let mut unverified_tracks: Vec<Track> = unverified_map.into_values().collect();
        unverified_tracks.sort_by(|a, b| score_any_track(b).total_cmp(&score_any_track(a)));
        unverified_tracks.truncate(20);

        let mut albums: Vec<CatalogAlbum> = album_map.into_values().collect();
        albums.sort_by(|a, b| {
            let sa = Self::score_album(a, &forms, query_is_ru, matched_artist_id)
                + match a.source.as_deref() {
                    Some("yandex") => 14.0,
                    Some("ytmusic") => 8.0,
                    Some("soundcloud") => 5.0,
                    Some("itunes") => 4.0,
                    _ => 0.0,
                };
            let sb = Self::score_album(b, &forms, query_is_ru, matched_artist_id)
                + match b.source.as_deref() {
                    Some("yandex") => 14.0,
                    Some("ytmusic") => 8.0,
                    Some("soundcloud") => 5.0,
                    Some("itunes") => 4.0,
                    _ => 0.0,
                };
            sb.total_cmp(&sa)
        });
        let mut seen_al_sig = HashSet::new();
        albums.retain(|al| {
            let sig = (artist_key(&al.artist), norm_text(&al.title));
            sig.0.is_empty() || sig.1.is_empty() || seen_al_sig.insert(sig)
        });
        albums.truncate(20);

        Ok((
            tracks,
            unverified_tracks,
            artists,
            albums,
            provider_status,
            has_more_tracks,
        ))
    }

    fn contains_query(
        tracks: &[Track],
        artists: &[CatalogArtist],
        albums: &[CatalogAlbum],
        query: &str,
    ) -> bool {
        let forms = build_query_forms(query);
        if forms.is_empty() {
            return false;
        }
        let matches = |text: &str| {
            let k = artist_key(text);
            let n = norm_text(text);
            forms
                .iter()
                .any(|f| (!f.key.is_empty() && k.contains(&f.key)) || (!f.norm.is_empty() && n.contains(&f.norm)))
        };
        artists.iter().any(|a| matches(&a.name))
            || tracks.iter().any(|t| {
                matches(&t.title)
                    || matches(&t.artist)
                    || matches(&format!("{} {}", t.artist, t.title))
                    || matches(&format!("{} {}", t.title, t.artist))
                    || t.contributors.iter().any(|c| matches(&c.name))
            })
            || albums.iter().any(|a| {
                matches(&a.title)
                    || matches(&a.artist)
                    || matches(&format!("{} {}", a.artist, a.title))
            })
    }

    // Continue the original query after the ranked first page using the SAME active providers.
    pub async fn search_track_page(&self, query: &str, index: usize) -> Result<Value> {
        self.search_track_page_with_providers(query, index, CatalogProviders::default())
            .await
    }

    pub async fn search_track_page_with_providers(
        &self,
        query: &str,
        index: usize,
        providers: CatalogProviders,
    ) -> Result<Value> {
        let q_raw = query.trim();
        let alias = resolve_alias(q_raw);
        let q = if !alias.is_empty() { alias.as_str() } else { q_raw };
        let encoded = urlencoding::encode(q);
        let page = index / 20;

        let ym_fut = async {
            if !providers.yandex {
                return (vec![], false, "disabled");
            }
            match tokio::time::timeout(
                Duration::from_millis(4500),
                self.fetch_yandex(format!("/search?type=track&text={encoded}&page={page}")),
            )
            .await
            {
                Ok(Ok(result)) => {
                    let rows = result
                        .pointer("/result/tracks/results")
                        .and_then(|v| v.as_array());
                    let total = result
                        .pointer("/result/tracks/total")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let next = (page + 1) * 20;
                    if let Some(arr) = rows {
                        let tracks: Vec<Track> = arr
                            .iter()
                            .filter(|r| {
                                r.get("type").and_then(|t| t.as_str()).unwrap_or("music") == "music"
                            })
                            .map(|r| self.normalize_yandex_track(r))
                            .collect();
                        let more = !arr.is_empty() && (total > next as u64 || arr.len() >= 20);
                        let st = if tracks.is_empty() { "empty" } else { "ok" };
                        (tracks, more, st)
                    } else {
                        (vec![], false, "empty")
                    }
                }
                Err(_) => (vec![], false, "timeout"),
                Ok(Err(_)) => (vec![], false, "error"),
            }
        };

        let ytm_fut = async {
            if !providers.ytmusic {
                return ProviderSearchResult {
                    status: "disabled",
                    ..Default::default()
                };
            }
            catalog_providers::search_ytmusic(&self.client, self, q, "tracks", page).await
        };

        let sc_fut = async {
            if !providers.soundcloud {
                return ProviderSearchResult {
                    status: "disabled",
                    ..Default::default()
                };
            }
            catalog_providers::search_soundcloud(&self.client, q, "tracks", index).await
        };

        let ((ym_tracks, ym_more, ym_st), ytm_res, sc_res) = tokio::join!(ym_fut, ytm_fut, sc_fut);

        let mut tracks: Vec<Track> = Vec::new();
        tracks.extend(ym_tracks);
        tracks.extend(ytm_res.tracks);
        tracks.extend(sc_res.tracks);
        let tracks = collapse_same_master_tracks(tracks);

        let mut unverified_tracks: Vec<Track> = Vec::new();
        unverified_tracks.extend(ytm_res.unverified_tracks);
        unverified_tracks.extend(sc_res.unverified_tracks);

        let more = ym_more || ytm_res.has_more_tracks || sc_res.has_more_tracks;
        let next = (page + 1) * 20;
        Ok(json!({
            "tracks": tracks,
            "unverifiedTracks": unverified_tracks,
            "nextIndex": (more && (!tracks.is_empty() || !unverified_tracks.is_empty())).then_some(next),
            "providerStatus": {
                "yandex": ym_st,
                "ytmusic": ytm_res.status,
                "itunes": if providers.itunes { "empty" } else { "disabled" },
                "soundcloud": sc_res.status
            }
        }))
    }

    pub async fn search_catalog(&self, query: &str, kind: &str) -> Result<Value> {
        self.search_catalog_with_providers(query, kind, CatalogProviders::default())
            .await
    }

    pub async fn search_catalog_with_providers(
        &self,
        query: &str,
        kind: &str,
        providers: CatalogProviders,
    ) -> Result<Value> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(json!({
                "query": "",
                "topResult": null,
                "tracks": [],
                "unverifiedTracks": [],
                "artists": [],
                "albums": [],
                "activeProviders": providers.active_names(),
                "providerStatus": {}
            }));
        }
        let (tracks, unverified_tracks, artists, albums, provider_status, has_more) =
            self.search_variants_with_providers(q, kind, providers).await?;
        let alt = alternate_layout(q);
        if !alt.is_empty()
            && !Self::contains_query(&tracks, &artists, &albums, q)
            && !Self::contains_query(&unverified_tracks, &[], &[], q)
        {
            if let Ok((ct, cu, ca, cal, pst, c_more)) =
                self.search_variants_with_providers(&alt, kind, providers).await
            {
                if Self::contains_query(&ct, &ca, &cal, &alt)
                    || Self::contains_query(&cu, &[], &[], &alt)
                {
                    let top = Self::pick_top_result(&alt, &ct, &ca, &cal);
                    return Ok(json!({
                        "query": q,
                        "correctedQuery": alt,
                        "topResult": top,
                        "tracks": ct,
                        "unverifiedTracks": cu,
                        "artists": ca,
                        "albums": cal,
                        "nextIndex": c_more.then_some(20usize),
                        "activeProviders": providers.active_names(),
                        "providerStatus": pst
                    }));
                }
            }
        }
        let top = Self::pick_top_result(q, &tracks, &artists, &albums);
        Ok(json!({
            "query": q,
            "topResult": top,
            "tracks": tracks,
            "unverifiedTracks": unverified_tracks,
            "artists": artists,
            "albums": albums,
            "nextIndex": has_more.then_some(20usize),
            "activeProviders": providers.active_names(),
            "providerStatus": provider_status
        }))
    }

    async fn detect_user_preferred_genres(&self, profile: &UserProfile) -> Vec<i64> {
        let mut weights: HashMap<i64, i64> = HashMap::new();
        let valid_genre = |gid: i64| HOME_GENRES.iter().any(|(id, _)| *id == gid);
        for sa in &profile.seed_artists {
            if let Some(gids) = RU_INDEX.0.get(&sa.id) {
                for &gid in gids {
                    if valid_genre(gid) {
                        *weights.entry(gid).or_insert(0) += sa.weight.max(1);
                    }
                }
            }
            for genre_name in self.get_artist_genres(sa.id) {
                let mapped = match genre_name.as_str() {
                    "rusrap" | "rap" | "foreignrap" | "hiphop" | "trap" => Some(116),
                    "ruspop" | "pop" | "rusestrada" => Some(132),
                    "rusrock" | "rock" | "hardrock" | "metal" | "rusmetal" | "punk" | "ruspunk" => {
                        Some(152)
                    }
                    "alternative" | "rusalternative" | "indie" | "rusindie" | "postpunk" => {
                        Some(85)
                    }
                    "electronics" | "electronic" | "ruselec" | "phonk" | "ambient" | "house" => {
                        Some(106)
                    }
                    "dance" | "disco" | "club" => Some(113),
                    "rnb" | "soul" | "russoul" => Some(165),
                    "jazz" | "smoothjazz" => Some(129),
                    "classical" | "classicalmasterpieces" | "neoclassical" => Some(98),
                    _ => None,
                };
                if let Some(gid) = mapped {
                    if valid_genre(gid) {
                        *weights.entry(gid).or_insert(0) += sa.weight.max(1);
                    }
                }
            }
        }
        let mut pairs: Vec<(i64, i64)> = weights.into_iter().collect();
        pairs.sort_by(|a, b| b.1.cmp(&a.1));
        pairs.into_iter().map(|(gid, _)| gid).collect()
    }

    fn order_genres(preferred: &[i64]) -> Vec<HomeGenre> {
        let pref_set: HashSet<i64> = preferred.iter().copied().collect();
        let mut out = vec![HomeGenre {
            id: 0,
            name: "Всё",
            preferred: None,
        }];
        for &pid in preferred {
            if let Some(&(_, name)) = HOME_GENRES.iter().find(|(id, _)| *id == pid) {
                out.push(HomeGenre {
                    id: pid,
                    name,
                    preferred: Some(true),
                });
            }
        }
        for &(gid, name) in &HOME_GENRES[1..] {
            if !pref_set.contains(&gid) {
                out.push(HomeGenre {
                    id: gid,
                    name,
                    preferred: None,
                });
            }
        }
        out
    }

    fn build_curated_from_pool(
        &self,
        id: &str,
        title: &str,
        description: &str,
        creator: &str,
        artist_ids: &[i64],
        exclude: Option<&HashSet<String>>,
        pool: &HashMap<i64, Vec<Track>>,
    ) -> Option<(CatalogPlaylist, Vec<Track>)> {
        let lists: Vec<Vec<Track>> = artist_ids
            .iter()
            .filter_map(|aid| pool.get(aid))
            .map(|list| {
                list.iter()
                    .filter(|t| exclude.map(|ex| !ex.contains(&t.id)).unwrap_or(true))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .filter(|l| !l.is_empty())
            .collect();
        let tracks = interleave_by_artist(lists, 24);
        if tracks.is_empty() {
            return None;
        }
        let cover_url = tracks
            .iter()
            .find_map(|t| (!t.cover_url.is_empty()).then(|| t.cover_url.clone()))
            .unwrap_or_default();
        let pl = CatalogPlaylist {
            id: json!(id),
            title: title.to_string(),
            description: description.to_string(),
            creator: creator.to_string(),
            nb_tracks: tracks.len() as i64,
            cover_url,
            link: String::new(),
        };
        self.curated_cache
            .lock()
            .insert(id.to_string(), (pl.clone(), tracks.clone(), now_ms() + CACHE_TTL_MS * 3));
        Some((pl, tracks))
    }

    pub async fn get_charts(&self, _profile: &UserProfile) -> Result<Value> {
        // Primary: real Yandex Music Top-100 chart (full contributors, HD covers, current hits)
        if let Ok(data) = self.fetch_yandex("/landing3/chart").await {
            if let Some(arr) = data.pointer("/result/chart/tracks").and_then(|v| v.as_array()) {
                let tracks: Vec<Track> = arr
                    .iter()
                    .take(30)
                    .filter_map(|item| item.get("track").or(Some(item)))
                    .map(|raw| self.normalize_yandex_track(raw))
                    .filter(|t| !t.title.is_empty())
                    .collect();
                if tracks.len() >= 5 {
                    let mut seen_art = HashSet::new();
                    let mut artists: Vec<CatalogArtist> = Vec::new();
                    for item in arr.iter().take(40) {
                        let raw_t = item.get("track").unwrap_or(item);
                        if let Some(a_arr) = raw_t.get("artists").and_then(|v| v.as_array()) {
                            for ra in a_arr {
                                let a = self.normalize_yandex_artist(ra);
                                if a.id > 0 && !a.name.is_empty() && seen_art.insert(a.id) {
                                    artists.push(a);
                                    if artists.len() >= 16 {
                                        break;
                                    }
                                }
                            }
                        }
                        if artists.len() >= 16 {
                            break;
                        }
                    }
                    let albums = extract_albums_from_tracks(&tracks);
                    return Ok(json!({
                        "tracks": tracks,
                        "albums": albums,
                        "artists": artists,
                        "playlists": []
                    }));
                }
            }
        }

        let data = self.fetch_deezer("/chart/0?limit=20").await?;
        let tracks: Vec<Track> = data
            .pointer("/tracks/data")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().map(|r| self.normalize_deezer_track(r)).collect())
            .unwrap_or_default();
        let albums: Vec<CatalogAlbum> = data
            .pointer("/albums/data")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().map(Self::normalize_deezer_album).collect())
            .unwrap_or_else(|| extract_albums_from_tracks(&tracks));
        let artists: Vec<CatalogArtist> = data
            .pointer("/artists/data")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().map(Self::normalize_deezer_artist).collect())
            .unwrap_or_default();
        let playlists: Vec<CatalogPlaylist> = data
            .pointer("/playlists/data")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().map(Self::normalize_deezer_playlist).collect())
            .unwrap_or_default();
        Ok(json!({
            "tracks": tracks,
            "albums": albums,
            "artists": artists,
            "playlists": playlists
        }))
    }

    pub async fn get_home_feed(
        &self,
        genre_id: i64,
        profile: &UserProfile,
        refresh: bool,
    ) -> Result<Value> {
        let gid = if HOME_GENRES.iter().any(|(id, _)| *id == genre_id) {
            genre_id
        } else {
            0
        };
        let rotation_seed = if refresh {
            (now_ms() / 1000) as usize
        } else {
            (now_ms() / (1000 * 60 * 30)) as usize
        };

        let preferred_genre_ids = self.detect_user_preferred_genres(profile).await;
        let ordered_genres = Self::order_genres(&preferred_genre_ids);
        let liked_ids: HashSet<String> = profile.liked_track_ids.iter().cloned().collect();
        let disliked_tracks: HashSet<&str> =
            profile.disliked_track_ids.iter().map(|s| s.as_str()).collect();
        let disliked_artists: HashSet<i64> = profile.disliked_artist_ids.iter().copied().collect();

        let genre_roster: Vec<(i64, &str)> = if gid == 0 {
            let active_gids: Vec<i64> = if !preferred_genre_ids.is_empty() {
                preferred_genre_ids.iter().copied().take(3).collect()
            } else {
                vec![116, 132, 152, 85]
            };
            let mut pooled = Vec::new();
            let mut seen = HashSet::new();
            for pg in active_gids {
                if let Some(&(_, list)) = RU_GENRE_ARTISTS.iter().find(|(id, _)| *id == pg) {
                    for &entry in list {
                        if seen.insert(entry.0) {
                            pooled.push(entry);
                        }
                    }
                }
            }
            pooled
        } else {
            RU_GENRE_ARTISTS
                .iter()
                .find(|(id, _)| *id == gid)
                .map(|(_, l)| l.to_vec())
                .unwrap_or_default()
        };

        let has_personal_taste = !profile.seed_artists.is_empty();

        // Pick rotated slice of the user's top seeds so Home stays fresh & personalized
        let rotated_seeds: Vec<_> = if has_personal_taste {
            let take_n = profile.seed_artists.len().min(8);
            let mut pool = profile.seed_artists.clone();
            if refresh && pool.len() > 3 {
                let shift = rotation_seed % pool.len();
                pool.rotate_left(shift);
            }
            pool.into_iter().take(take_n).collect()
        } else {
            vec![]
        };

        let relevant_seeds: Vec<_> = if gid == 0 {
            rotated_seeds.iter().take(5).cloned().collect()
        } else {
            rotated_seeds
                .iter()
                .filter(|sa| {
                    RU_INDEX
                        .0
                        .get(&sa.id)
                        .map(|g| g.contains(&gid))
                        .unwrap_or(false)
                })
                .take(3)
                .cloned()
                .collect()
        };

        let rel_futs: Vec<_> = relevant_seeds
            .iter()
            .take(4)
            .map(|sa| self.fetch_artist_related_any(sa.id, 10))
            .collect();
        let rel_results = futures_util::future::join_all(rel_futs).await;
        let seed_set_all: HashSet<i64> = profile.seed_artists.iter().map(|a| a.id).collect();
        let mut rel_overlap: HashMap<i64, (CatalogArtist, usize)> = HashMap::new();
        let mut first_rel_ids = Vec::new();
        for (idx, arr) in rel_results.into_iter().enumerate() {
            for a in arr {
                if a.id <= 0 || a.name.is_empty() || disliked_artists.contains(&a.id) {
                    continue;
                }
                if idx == 0 && first_rel_ids.len() < 6 {
                    first_rel_ids.push(a.id);
                }
                if !seed_set_all.contains(&a.id) {
                    rel_overlap
                        .entry(a.id)
                        .and_modify(|(_, c)| *c += 1)
                        .or_insert((a, 1));
                }
            }
        }
        let mut related_ranked: Vec<(CatalogArtist, usize)> = rel_overlap.into_values().collect();
        related_ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.nb_fan.cmp(&a.0.nb_fan)));
        let related_artists: Vec<CatalogArtist> =
            related_ranked.into_iter().map(|(a, _)| a).collect();

        let selected_roster = rotate_slice(&genre_roster, 10, rotation_seed);
        let dedup_limit = |lists: &[Vec<i64>], cap: usize| -> Vec<i64> {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            for list in lists {
                for &id in list {
                    if id > 0 && !disliked_artists.contains(&id) && seen.insert(id) {
                        out.push(id);
                        if out.len() >= cap {
                            return out;
                        }
                    }
                }
            }
            out
        };

        // When user has personal taste on Home (gid == 0), NEVER dilute with unrelated RU_GENRE_ARTISTS!
        let track_artist_ids = if has_personal_taste && gid == 0 {
            dedup_limit(
                &[
                    related_artists.iter().take(6).map(|a| a.id).collect(),
                    relevant_seeds.iter().take(5).map(|a| a.id).collect(),
                ],
                10,
            )
        } else {
            dedup_limit(
                &[
                    relevant_seeds.iter().take(3).map(|a| a.id).collect(),
                    related_artists.iter().take(4).map(|a| a.id).collect(),
                    selected_roster.iter().map(|a| a.0).collect(),
                ],
                10,
            )
        };
        let album_artist_ids = if has_personal_taste && gid == 0 {
            dedup_limit(
                &[
                    relevant_seeds.iter().take(5).map(|a| a.id).collect(),
                    related_artists.iter().take(4).map(|a| a.id).collect(),
                ],
                8,
            )
        } else {
            dedup_limit(
                &[
                    relevant_seeds.iter().take(4).map(|a| a.id).collect(),
                    related_artists.iter().take(3).map(|a| a.id).collect(),
                    selected_roster.iter().take(6).map(|a| a.0).collect(),
                ],
                8,
            )
        };
        let artist_card_ids = if has_personal_taste && gid == 0 {
            dedup_limit(
                &[
                    related_artists.iter().take(12).map(|a| a.id).collect(),
                    relevant_seeds.iter().take(4).map(|a| a.id).collect(),
                ],
                12,
            )
        } else {
            dedup_limit(
                &[
                    related_artists.iter().take(6).map(|a| a.id).collect(),
                    selected_roster.iter().map(|a| a.0).collect(),
                ],
                12,
            )
        };

        struct DynamicBp {
            id: String,
            title: String,
            description: String,
            creator: String,
            artist_ids: Vec<i64>,
            exclude_liked: bool,
        }
        let mut blueprints: Vec<DynamicBp> = Vec::new();
        if gid == 0 && has_personal_taste {
            let mut mix_ids: Vec<i64> = rotated_seeds.iter().take(4).map(|a| a.id).collect();
            mix_ids.extend(related_artists.iter().take(4).map(|a| a.id));
            blueprints.push(DynamicBp {
                id: "ru:personal-mix".into(),
                title: "Микс дня".into(),
                description: "По вашим любимым трекам и близким исполнителям".into(),
                creator: "Для вас".into(),
                artist_ids: mix_ids,
                exclude_liked: false,
            });
            if related_artists.len() >= 2 {
                blueprints.push(DynamicBp {
                    id: "ru:discover".into(),
                    title: "Новые открытия".into(),
                    description: "Близкие по звучанию артисты, которых ещё нет в любимом".into(),
                    creator: "Для вас".into(),
                    artist_ids: related_artists.iter().take(8).map(|a| a.id).collect(),
                    exclude_liked: true,
                });
            }
            // Generate up to 2 rotating "В стиле <Artist>" personal shelves from user's own taste!
            for (slot, lead) in relevant_seeds.iter().take(2).enumerate() {
                if lead.name.is_empty() {
                    continue;
                }
                let mut wave_ids = vec![lead.id];
                if slot == 0 {
                    wave_ids.extend(first_rel_ids.iter().copied());
                } else {
                    wave_ids.extend(related_artists.iter().skip(2).take(5).map(|a| a.id));
                }
                blueprints.push(DynamicBp {
                    id: format!("ru:artist-wave:{}", lead.id),
                    title: format!("В стиле {}", lead.name),
                    description: format!("{} и близкие по духу артисты", lead.name),
                    creator: "Для вас".into(),
                    artist_ids: wave_ids,
                    exclude_liked: false,
                });
            }
        }

        // Only add editorial playlists when user has NO personal taste (cold start) or explicitly browses a genre tab
        if !has_personal_taste || gid != 0 {
            let pref_set: HashSet<i64> = preferred_genre_ids.iter().copied().collect();
            let mut editorial: Vec<&CuratedBlueprint> = CURATED_RU_PLAYLISTS
                .iter()
                .filter(|bp| gid == 0 || bp.genre_id == gid)
                .collect();
            editorial.sort_by_key(|bp| if pref_set.contains(&bp.genre_id) { 0 } else { 1 });
            for bp in editorial {
                if blueprints.len() >= 6 {
                    break;
                }
                blueprints.push(DynamicBp {
                    id: bp.id.to_string(),
                    title: bp.title.to_string(),
                    description: bp.description.to_string(),
                    creator: bp.creator.to_string(),
                    artist_ids: bp.artist_ids.to_vec(),
                    exclude_liked: false,
                });
            }
        }

        let blueprint_lead_ids: Vec<i64> = blueprints
            .iter()
            .flat_map(|bp| bp.artist_ids.iter().take(2).copied())
            .collect();
        let blueprint_rest_ids: Vec<i64> = blueprints
            .iter()
            .flat_map(|bp| bp.artist_ids.iter().skip(2).take(2).copied())
            .collect();
        let all_top_ids = dedup_limit(
            &[
                track_artist_ids.clone(),
                blueprint_lead_ids,
                blueprint_rest_ids,
            ],
            24,
        );

        let related_ids_set: HashSet<i64> = related_artists.iter().map(|a| a.id).collect();
        let missing_artist_ids: Vec<i64> = artist_card_ids
            .iter()
            .copied()
            .filter(|id| !related_ids_set.contains(id))
            .take(6)
            .collect();

        let (top_entries, album_lists, artist_details) = tokio::join!(
            futures_util::future::join_all(all_top_ids.iter().map(|&id| async move {
                let list = self.fetch_artist_top_tracks(id, 10).await;
                let tracks: Vec<Track> = list
                    .iter()
                    .map(|r| self.normalize_any_track(r))
                    .collect();
                (id, tracks)
            })),
            futures_util::future::join_all(album_artist_ids.iter().take(4).map(|&id| async move {
                let items = self.fetch_artist_albums_any(id, 6).await;
                (id, items)
            })),
            futures_util::future::join_all(
                missing_artist_ids
                    .iter()
                    .map(|&id| self.fetch_artist_detail_any(id))
            )
        );

        let mut top_pool: HashMap<i64, Vec<Track>> = HashMap::new();
        let mut artist_names: HashMap<i64, String> = RU_INDEX
            .2
            .iter()
            .map(|(&id, &name)| (id, name.to_string()))
            .collect();
        for sa in &profile.seed_artists {
            if !sa.name.is_empty() {
                artist_names.insert(sa.id, sa.name.clone());
            }
        }
        for ra in &related_artists {
            if !ra.name.is_empty() {
                artist_names.insert(ra.id, ra.name.clone());
            }
        }
        for (id, mut list) in top_entries {
            list.retain(|t| !disliked_tracks.contains(t.id.as_str())
                && !disliked_artists.contains(&t.artist_id)
                && !t.contributors.iter().any(|a| disliked_artists.contains(&a.id)));
            for t in &list {
                if t.artist_id > 0 && !t.artist.is_empty() {
                    artist_names
                        .entry(t.artist_id)
                        .or_insert_with(|| t.artist.clone());
                }
            }
            top_pool.insert(id, list);
        }

        let mut fetched_artists = Vec::new();
        for a in artist_details.into_iter().flatten() {
            if a.id > 0 && !a.name.is_empty() {
                artist_names.insert(a.id, a.name.clone());
                fetched_artists.push(a);
            }
        }

        let ru_tracks = interleave_by_artist(
            track_artist_ids
                .iter()
                .map(|id| {
                    top_pool
                        .get(id)
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|t| {
                            !disliked_tracks.contains(t.id.as_str())
                                && !disliked_artists.contains(&t.artist_id)
                        })
                        .collect()
                })
                .collect(),
            20,
        );

        let mut ru_playlists = Vec::new();
        let mut shelf_tracks = HashSet::new();
        for bp in &blueprints {
            let mut excluded = shelf_tracks.clone();
            if bp.exclude_liked { excluded.extend(liked_ids.iter().cloned()); }
            if let Some((pl, tracks)) = self.build_curated_from_pool(
                &bp.id,
                &bp.title,
                &bp.description,
                &bp.creator,
                &bp.artist_ids,
                Some(&excluded),
                &top_pool,
            ) {
                shelf_tracks.extend(tracks.into_iter().map(|t| t.id));
                ru_playlists.push(pl);
            }
        }

        let mut seen_alb = HashSet::new();
        let mut ru_albums = Vec::new();
        for (aid, mut items) in album_lists {
            let artist_name = artist_names.get(&aid).cloned().unwrap_or_default();
            for alb in &mut items {
                if alb.artist.is_empty() {
                    alb.artist = artist_name.clone();
                    alb.artist_id = aid;
                }
            }
            items.sort_by(|a, b| b.release_date.cmp(&a.release_date));
            let mut taken = 0;
            for alb in items {
                if alb.id > 0 && !alb.title.is_empty() && seen_alb.insert(alb.id) {
                    ru_albums.push(alb);
                    taken += 1;
                    if taken >= 2 {
                        break;
                    }
                }
            }
        }
        ru_albums.sort_by(|a, b| b.release_date.cmp(&a.release_date));
        ru_albums.truncate(14);
        if ru_albums.is_empty() {
            ru_albums = extract_albums_from_tracks(&ru_tracks);
        }

        let mut artist_out = Vec::new();
        let mut seen_art = HashSet::new();
        for a in related_artists.into_iter().chain(fetched_artists) {
            if seen_art.insert(a.id) {
                artist_out.push(a);
                if artist_out.len() >= 14 {
                    break;
                }
            }
        }

        // If user has only retired legacy IDs that yield 0 live tracks, gracefully fall back to Yandex Music chart
        // so Home is never empty or dependent on dead Deezer IDs.
        if ru_tracks.is_empty() {
            if let Ok(chart) = self.get_charts(profile).await {
                let chart_tracks: Vec<Track> = chart
                    .get("tracks")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|t| serde_json::from_value(t.clone()).ok())
                    .collect();
                if !chart_tracks.is_empty() {
                    return Ok(self.editorial_feed(gid, profile, chart_tracks));
                }
            }
        }

        Ok(json!({
            "genreId": gid,
            "genres": ordered_genres,
            "preferredGenreIds": preferred_genre_ids,
            "personalized": has_personal_taste,
            "tracks": ru_tracks,
            "forgottenFavorites": profile.forgotten_favorites.iter().take(10).collect::<Vec<_>>(),
            "playlists": ru_playlists,
            "artists": artist_out,
            "albums": ru_albums,
        }))
    }

    pub fn editorial_feed(&self, gid: i64, profile: &UserProfile, tracks: Vec<Track>) -> Value {
        let mut seen = HashSet::new();
        let eligible: Vec<_> = tracks.into_iter().filter(|track| {
            !track.id.is_empty() && !track.title.is_empty()
                && !profile.disliked_track_ids.contains(&track.id)
                && !profile.disliked_artist_ids.contains(&track.artist_id)
                && !track.contributors.iter().any(|a| profile.disliked_artist_ids.contains(&a.id))
                && seen.insert(if track.isrc.is_empty() { track.id.clone() } else { track.isrc.clone() })
        }).take(24).collect();
        let albums = extract_albums_from_tracks(&eligible);
        let mut artists = Vec::new();
        let mut artist_ids = HashSet::new();
        for t in &eligible {
            if t.artist_id > 0 && artist_ids.insert(t.artist_id) {
                artists.push(json!({"id":t.artist_id,"name":t.artist,"picture_url":""}));
            }
        }
        json!({"genreId":gid, "genres":Self::order_genres(&[]), "preferredGenreIds":[],
            "personalized":false, "tracks":eligible, "albums":albums, "artists":artists,
            "playlists":[], "forgottenFavorites":profile.forgotten_favorites.iter().take(10).collect::<Vec<_>>()})
    }

    pub fn home_genre_name(id: i64) -> Option<&'static str> {
        HOME_GENRES.iter().find(|(gid, _)| *gid == id && id != 0).map(|(_, name)| *name)
    }

    pub async fn get_catalog_playlist(
        &self,
        playlist_id: &str,
        profile: &UserProfile,
    ) -> Result<Value> {
        let raw_id = playlist_id.trim();
        if raw_id.starts_with("ru:") {
            if let Some((pl, tracks, exp)) = self.curated_cache.lock().get(raw_id).cloned() {
                if now_ms() < exp {
                    return Ok(json!({ "playlist": pl, "tracks": tracks }));
                }
            }
            if let Some(bp) = CURATED_RU_PLAYLISTS.iter().find(|p| p.id == raw_id) {
                // Curated Russian shelves use live Yandex Music search instead of retired Deezer IDs.
                let encoded_title = urlencoding::encode(bp.title);
                if let Ok(val) = self
                    .fetch_yandex(format!("/search?type=track&text={encoded_title}&page=0"))
                    .await
                {
                    let tracks: Vec<Track> = val
                        .pointer("/result/tracks/results")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter(|r| {
                                    r.get("type").and_then(|t| t.as_str()).unwrap_or("music")
                                        == "music"
                                })
                                .map(|r| self.normalize_yandex_track(r))
                                .filter(|t| !t.title.is_empty())
                                .take(24)
                                .collect()
                        })
                        .unwrap_or_default();
                    if !tracks.is_empty() {
                        let cover_url = tracks
                            .iter()
                            .find_map(|t| (!t.cover_url.is_empty()).then(|| t.cover_url.clone()))
                            .unwrap_or_default();
                        let pl = CatalogPlaylist {
                            id: json!(bp.id),
                            title: bp.title.to_string(),
                            description: bp.description.to_string(),
                            creator: bp.creator.to_string(),
                            nb_tracks: tracks.len() as i64,
                            cover_url,
                            link: String::new(),
                        };
                        self.curated_cache.lock().insert(
                            bp.id.to_string(),
                            (pl.clone(), tracks.clone(), now_ms() + CACHE_TTL_MS * 3),
                        );
                        return Ok(json!({ "playlist": pl, "tracks": tracks }));
                    }
                }
            }
            if let Some(rest) = raw_id.strip_prefix("ru:artist-wave:") {
                if let Ok(aid) = rest.parse::<i64>() {
                    if aid > 0 {
                        let (art, rel) = tokio::join!(
                            self.fetch_artist_detail_any(aid),
                            self.fetch_artist_related_any(aid, 6)
                        );
                        let name = art
                            .as_ref()
                            .map(|a| a.name.clone())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "артиста".into());
                        let mut ids = vec![aid];
                        for a in rel {
                            if a.id > 0 && !ids.contains(&a.id) {
                                ids.push(a.id);
                            }
                        }
                        let futs: Vec<_> = ids
                            .iter()
                            .take(8)
                            .map(|&id| async move {
                                let list = self.fetch_artist_top_tracks(id, 10).await;
                                (
                                    id,
                                    list.iter()
                                        .map(|r| self.normalize_any_track(r))
                                        .collect::<Vec<_>>(),
                                )
                            })
                            .collect();
                        let pool: HashMap<i64, Vec<Track>> =
                            futures_util::future::join_all(futs).await.into_iter().collect();
                        if let Some((pl, tracks)) = self.build_curated_from_pool(
                            raw_id,
                            &format!("В стиле {name}"),
                            &format!("{name} и близкие по духу артисты"),
                            "Для вас",
                            &ids,
                            None,
                            &pool,
                        ) {
                            return Ok(json!({ "playlist": pl, "tracks": tracks }));
                        }
                    }
                }
            }
            if raw_id == "ru:personal-mix" || raw_id == "ru:discover" {
                let _ = self.get_home_feed(0, profile, false).await;
                if let Some((pl, tracks, _)) = self.curated_cache.lock().get(raw_id).cloned() {
                    return Ok(json!({ "playlist": pl, "tracks": tracks }));
                }
            }
            return Err(anyhow!("Подборка не найдена"));
        }

        let id: i64 = raw_id
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| anyhow!("Invalid playlist id"))?;
        let raw = self.fetch_deezer(&format!("/playlist/{id}")).await?;
        let playlist = Self::normalize_deezer_playlist(&raw);
        let tracks: Vec<Track> = raw
            .pointer("/tracks/data")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter(|t| t.get("id").is_some() && t.get("title").is_some())
                    .map(|t| self.normalize_deezer_track(t))
                    .collect()
            })
            .unwrap_or_default();
        Ok(json!({ "playlist": playlist, "tracks": tracks }))
    }

    pub async fn get_artist_mix(&self, raw_ids: &[String]) -> Result<Value> {
        let mut ids = Vec::new();
        for s in raw_ids {
            if let Ok(n) = s.parse::<i64>() {
                if n > 0 && !ids.contains(&n) {
                    ids.push(n);
                    if ids.len() >= 3 {
                        break;
                    }
                }
            }
        }
        if ids.is_empty() {
            return Ok(json!({ "artists": [], "tracks": [] }));
        }
        let rel_futs: Vec<_> = ids
            .iter()
            .map(|&id| self.fetch_artist_related_any(id, 6))
            .collect();
        let mut seen: HashSet<i64> = ids.iter().copied().collect();
        let mut related = Vec::new();
        for list in futures_util::future::join_all(rel_futs).await {
            for a in list {
                if a.id > 0 && seen.insert(a.id) {
                    related.push(a);
                }
            }
        }
        let sample: Vec<CatalogArtist> = related.iter().take(4).cloned().collect();
        let top_futs: Vec<_> = sample
            .iter()
            .map(|a| self.fetch_artist_top_tracks(a.id, 4))
            .collect();
        let top_lists = futures_util::future::join_all(top_futs).await;
        let mut raw_tracks = Vec::new();
        for (list, artist) in top_lists.into_iter().zip(sample.iter()) {
            for item in list {
                let mut t = self.normalize_any_track(&item);
                if t.artist.is_empty() {
                    t.artist = artist.name.clone();
                    t.artist_id = artist.id;
                }
                raw_tracks.push(t);
            }
        }
        let tracks: Vec<Track> = unique_recordings(raw_tracks).into_iter().take(10).collect();
        related.truncate(10);
        Ok(json!({ "artists": related, "tracks": tracks }))
    }

    pub async fn get_personal_wave(
        &self,
        profile: &UserProfile,
        exclude_ids: &[String],
        mood: &str,
    ) -> Result<Value> {
        let disliked_tracks: HashSet<&str> =
            profile.disliked_track_ids.iter().map(|s| s.as_str()).collect();
        let disliked_artists: HashSet<i64> = profile.disliked_artist_ids.iter().copied().collect();
        let exclude: HashSet<&str> = exclude_ids
            .iter()
            .map(|s| s.as_str())
            .chain(disliked_tracks.iter().copied())
            .collect();
        let recent: HashSet<&str> = profile
            .recent_track_ids
            .iter()
            .take(20)
            .map(|s| s.as_str())
            .collect();
        let liked: HashSet<&str> = profile.liked_track_ids.iter().map(|s| s.as_str()).collect();

        let seed_artists: Vec<_> = profile
            .seed_artists
            .iter()
            .filter(|a| a.id > 0 && !disliked_artists.contains(&a.id))
            .cloned()
            .collect();

        let mut pool_ids: Vec<i64> = Vec::new();
        if mood == "familiar" && !seed_artists.is_empty() {
            pool_ids.extend(seed_artists.iter().take(8).map(|a| a.id));
        } else if mood == "discovery" && !seed_artists.is_empty() {
            let futs: Vec<_> = seed_artists
                .iter()
                .take(3)
                .map(|sa| self.fetch_artist_related_any(sa.id, 6))
                .collect();
            let seed_set: HashSet<i64> = seed_artists.iter().map(|a| a.id).collect();
            for list in futures_util::future::join_all(futs).await {
                for a in list {
                    if a.id > 0 && !seed_set.contains(&a.id) && !disliked_artists.contains(&a.id) {
                        pool_ids.push(a.id);
                    }
                }
            }
        } else {
            let futs: Vec<_> = seed_artists
                .iter()
                .take(3)
                .map(|sa| self.fetch_artist_related_any(sa.id, 6))
                .collect();
            let mut rel_ids = Vec::new();
            for list in futures_util::future::join_all(futs).await {
                for a in list {
                    if a.id > 0 && !disliked_artists.contains(&a.id) {
                        rel_ids.push(a.id);
                    }
                }
            }
            pool_ids.extend(seed_artists.iter().take(4).map(|a| a.id));
            pool_ids.extend(rel_ids.into_iter().take(6));
        }

        let mut dedup_ids = Vec::new();
        for id in pool_ids {
            if !dedup_ids.contains(&id) {
                dedup_ids.push(id);
                if dedup_ids.len() >= 10 {
                    break;
                }
            }
        }

        let disliked_tracks_ref = &disliked_tracks;
        let disliked_artists_ref = &disliked_artists;
        let exclude_ref = &exclude;
        let liked_ref = &liked;
        let top_lists: Vec<Vec<Track>> = futures_util::future::join_all(
            dedup_ids.into_iter().map(|aid| async move {
                self.fetch_artist_top_tracks(aid, 10)
                    .await
                    .iter()
                    .map(|r| self.normalize_any_track(r))
                    .filter(|t| {
                        !t.id.is_empty()
                            && t.release_tier.as_deref() != Some("unverified")
                            && !disliked_tracks_ref.contains(t.id.as_str())
                            && !disliked_artists_ref.contains(&t.artist_id)
                            && !exclude_ref.contains(t.id.as_str())
                            && !(mood == "discovery" && liked_ref.contains(t.id.as_str()))
                    })
                    .collect()
            }),
        )
        .await;

        let fresh_lists: Vec<Vec<Track>> = top_lists
            .iter()
            .map(|l| {
                l.iter()
                    .filter(|t| !recent.contains(t.id.as_str()))
                    .cloned()
                    .collect()
            })
            .collect();
        let mut tracks = interleave_by_artist(fresh_lists, 20);
        if tracks.len() < 8 {
            tracks = interleave_by_artist(top_lists, 20);
        }
        Ok(json!({ "mood": mood, "tracks": tracks }))
    }

    fn yandex_artist_trusted_links(brief: &Value) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(arr) = brief.pointer("/result/artist/links").and_then(Value::as_array) {
            for item in arr {
                if let Some(href) = item.get("href").and_then(Value::as_str) {
                    let trimmed = href.trim();
                    if !trimmed.is_empty() && !out.iter().any(|u| u == trimmed) {
                        out.push(trimmed.to_string());
                    }
                }
            }
        }
        out
    }

    fn attach_artist_identity_meta(
        val: &mut Value,
        requested_id: i64,
        canonical_id: i64,
        linked_ids: Vec<i64>,
        yandex_fallback: Option<&str>,
    ) {
        if let Some(obj) = val.as_object_mut() {
            obj.insert("requestedArtistId".into(), json!(requested_id));
            obj.insert("canonicalArtistId".into(), json!(canonical_id));
            obj.insert("linkedArtistIds".into(), json!(linked_ids));
            if !obj.contains_key("exclusiveTracks") {
                obj.insert("exclusiveTracks".into(), json!([]));
            }
            if !obj.contains_key("linkedSources") {
                obj.insert("linkedSources".into(), json!([]));
            }
            if let Some(reason) = yandex_fallback {
                obj.insert("yandexFallback".into(), json!(reason));
            }
        }
    }

    async fn get_yandex_artist_data(
        &self,
        ym_id: i64,
        requested_id: Option<i64>,
    ) -> Result<Value> {
        let (brief_res, tracks_res, albums_res) = tokio::join!(
            self.fetch_yandex(format!("/artists/{ym_id}/brief-info")),
            self.fetch_yandex(format!("/artists/{ym_id}/tracks?page=0&page-size=50")),
            self.fetch_yandex(format!(
                "/artists/{ym_id}/direct-albums?page=0&page-size=100&sort-by=year"
            ))
        );
        let brief = brief_res?;
        let artist_raw = brief
            .pointer("/result/artist")
            .ok_or_else(|| anyhow!("Yandex artist missing"))?;
        let mut normalized = self.normalize_yandex_artist(artist_raw);
        if decode_ym_id(normalized.id) != Some(ym_id) {
            return Err(anyhow!("Yandex artist ID mismatch"));
        }
        if let Some(count) = brief
            .pointer("/result/stats/lastMonthListeners")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
        {
            normalized.monthly_listeners = Some(count);
            normalized.monthly_listeners_source = Some("Яндекс Музыка".into());
        }
        let artist = json!(normalized);

        let mut popular_raw: Vec<Track> = Vec::new();
        if let Some(arr) = brief
            .pointer("/result/popularTracks")
            .and_then(|v| v.as_array())
        {
            for r in arr {
                popular_raw.push(self.normalize_yandex_track(r));
            }
        }
        let popular_tracks =
            collapse_same_master_tracks(deduplicate_tracks_smart(popular_raw));

        let mut page0_raw_count: usize = 0;
        let mut page0_vec: Vec<Track> = Vec::new();
        let mut pager_total: Option<u64> = None;
        let mut pager_per_page: usize = 50;
        if let Ok(tv) = tracks_res {
            if let Some(pager) = tv.pointer("/result/pager") {
                pager_total = pager.get("total").and_then(Value::as_u64);
                if let Some(pp) = pager.get("perPage").and_then(Value::as_u64) {
                    if pp > 0 {
                        pager_per_page = pp as usize;
                    }
                }
            }
            if let Some(arr) = tv.pointer("/result/tracks").and_then(|v| v.as_array()) {
                page0_raw_count = arr.len();
                for r in arr {
                    page0_vec.push(self.normalize_yandex_track(r));
                }
            }
        }
        let has_more = match pager_total {
            Some(tot) => (page0_raw_count as u64) < tot && page0_raw_count > 0,
            None => page0_raw_count >= 50,
        };
        let next_page = has_more.then_some(1usize);

        let mut all_tracks = if !page0_vec.is_empty() {
            collapse_same_master_tracks(deduplicate_tracks_smart(page0_vec))
        } else {
            popular_tracks.clone()
        };
        if !has_more && !popular_tracks.is_empty() {
            let mut merged = all_tracks;
            for pt in &popular_tracks {
                if !merged.iter().any(|t| t.id == pt.id) {
                    merged.push(pt.clone());
                }
            }
            all_tracks = collapse_same_master_tracks(deduplicate_tracks_smart(merged));
        }

        // Keep popularTracks strictly separate from full discography.
        let top_tracks = if !popular_tracks.is_empty() {
            popular_tracks.clone()
        } else {
            all_tracks.iter().take(20).cloned().collect()
        };

        let mut albums: Vec<CatalogAlbum> = Vec::new();
        let mut seen_alb_ids = HashSet::new();
        if let Ok(av) = albums_res {
            if let Some(arr) = av.pointer("/result/albums").and_then(|v| v.as_array()) {
                for r in arr {
                    let al = self.normalize_yandex_album(r);
                    if al.id > 0 && !al.title.is_empty() && seen_alb_ids.insert(al.id) {
                        albums.push(al);
                    }
                }
            }
        }
        if let Some(arr) = brief.pointer("/result/albums").and_then(|v| v.as_array()) {
            for r in arr {
                let al = self.normalize_yandex_album(r);
                if al.id > 0 && !al.title.is_empty() && seen_alb_ids.insert(al.id) {
                    albums.push(al);
                }
            }
        }
        albums.sort_by(|a, b| b.release_date.cmp(&a.release_date));

        let related: Vec<CatalogArtist> = brief
            .pointer("/result/similarArtists")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|r| self.normalize_yandex_artist(r))
                    .filter(|a| a.id > 0 && !a.name.is_empty() && !a.picture_url.is_empty())
                    .take(12)
                    .collect()
            })
            .unwrap_or_default();

        let linked_artist_ids = self.linked_encoded_artist_ids(
            "yandex",
            &ym_id.to_string(),
            normalized.id,
            requested_id,
        );

        Ok(json!({
            "artist": artist,
            "popularTracks": popular_tracks,
            "topTracks": top_tracks,
            "allTracks": all_tracks,
            "tracksMeta": {
                "total": pager_total,
                "page": 0,
                "perPage": pager_per_page,
                "hasMore": has_more,
                "nextPage": next_page,
                "cursor": Value::Null,
                "strategy": "yandex_pages"
            },
            "exclusiveTracks": [],
            "linkedSources": [],
            "albums": albums,
            "related": related,
            "requestedArtistId": requested_id.unwrap_or(normalized.id),
            "canonicalArtistId": normalized.id,
            "linkedArtistIds": linked_artist_ids
        }))
    }

    async fn confirm_yandex_match_for_profile(
        &self,
        source_profile: &ArtistIdentityProfile,
    ) -> std::result::Result<Option<(i64, crate::models::IdentityLink)>, &'static str> {
        let name = source_profile.name.trim();
        let target_key = artist_key(name);
        if target_key.is_empty() {
            return Ok(None);
        }
        let work = async {
            let search_res = self
                .fetch_yandex(format!(
                    "/search?type=artist&text={}&page=0",
                    urlencoding::encode(name)
                ))
                .await;
            let mut candidate_ym_ids: Vec<i64> = Vec::new();
            let mut saw_ok = false;

            if let Ok(data) = search_res {
                saw_ok = true;
                if let Some(arr) = data.pointer("/result/artists/results").and_then(Value::as_array) {
                    for item in arr {
                        let cand = self.normalize_yandex_artist(item);
                        if artist_key(&cand.name) == target_key {
                            if let Some(ym_id) = decode_ym_id(cand.id) {
                                if !candidate_ym_ids.contains(&ym_id) {
                                    candidate_ym_ids.push(ym_id);
                                    if candidate_ym_ids.len() >= 3 {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if candidate_ym_ids.is_empty() {
                if let Ok(all_data) = self
                    .fetch_yandex(format!(
                        "/search?type=all&text={}&page=0",
                        urlencoding::encode(name)
                    ))
                    .await
                {
                    saw_ok = true;
                    if all_data.pointer("/result/best/type").and_then(Value::as_str) == Some("artist") {
                        if let Some(raw) = all_data.pointer("/result/best/result") {
                            let cand = self.normalize_yandex_artist(raw);
                            if artist_key(&cand.name) == target_key {
                                if let Some(ym_id) = decode_ym_id(cand.id) {
                                    if !candidate_ym_ids.contains(&ym_id) {
                                        candidate_ym_ids.push(ym_id);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(tracks_arr) =
                        all_data.pointer("/result/tracks/results").and_then(Value::as_array)
                    {
                        for raw_t in tracks_arr {
                            if let Some(arts) = raw_t.get("artists").and_then(Value::as_array) {
                                for a in arts {
                                    let cname = a.get("name").and_then(Value::as_str).unwrap_or("");
                                    let cid = a
                                        .get("id")
                                        .and_then(|v| {
                                            v.as_i64()
                                                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                                        })
                                        .unwrap_or(0);
                                    if cid > 0
                                        && artist_key(cname) == target_key
                                        && !candidate_ym_ids.contains(&cid)
                                    {
                                        candidate_ym_ids.push(cid);
                                        if candidate_ym_ids.len() >= 3 {
                                            break;
                                        }
                                    }
                                }
                            }
                            if candidate_ym_ids.len() >= 3 {
                                break;
                            }
                        }
                    }
                }
            }

            if !saw_ok {
                return Err("error");
            }
            if candidate_ym_ids.is_empty() {
                return Ok(None);
            }

            let probes = futures_util::future::join_all(candidate_ym_ids.into_iter().map(|ym_id| {
                async move {
                    let (brief_res, tracks_res, albums_res) = tokio::join!(
                        self.fetch_yandex(format!("/artists/{ym_id}/brief-info")),
                        self.fetch_yandex(format!("/artists/{ym_id}/tracks?page=0&page-size=50")),
                        self.fetch_yandex(format!(
                            "/artists/{ym_id}/direct-albums?page=0&page-size=50&sort-by=year"
                        ))
                    );
                    let brief = brief_res.ok()?;
                    let artist_raw = brief.pointer("/result/artist")?;
                    let norm = self.normalize_yandex_artist(artist_raw);
                    let mut ym_tracks: Vec<Track> = Vec::new();
                    if let Some(arr) = brief.pointer("/result/popularTracks").and_then(Value::as_array) {
                        for r in arr {
                            ym_tracks.push(self.normalize_yandex_track(r));
                        }
                    }
                    if let Ok(tv) = tracks_res {
                        if let Some(arr) = tv.pointer("/result/tracks").and_then(Value::as_array) {
                            for r in arr {
                                ym_tracks.push(self.normalize_yandex_track(r));
                            }
                        }
                    }
                    let mut ym_albums: Vec<String> = Vec::new();
                    if let Ok(av) = albums_res {
                        if let Some(arr) = av.pointer("/result/albums").and_then(Value::as_array) {
                            for r in arr {
                                if let Some(t) = r.get("title").and_then(Value::as_str) {
                                    if !t.trim().is_empty() {
                                        ym_albums.push(t.trim().to_string());
                                    }
                                }
                            }
                        }
                    }
                    let monthly_listeners = brief
                        .pointer("/result/stats/lastMonthListeners")
                        .and_then(Value::as_u64)
                        .filter(|n| *n > 0);
                    let trusted_links = Self::yandex_artist_trusted_links(&brief);
                    let ym_profile = ArtistIdentityProfile {
                        service: "yandex".into(),
                        native_id: ym_id.to_string(),
                        encoded_id: norm.id,
                        name: norm.name,
                        external_urls: vec![format!("https://music.yandex.ru/artist/{ym_id}")],
                        trusted_outgoing_urls: trusted_links,
                        tracks: ym_tracks,
                        album_titles: ym_albums,
                        verified: true,
                        followers: None,
                        monthly_listeners,
                    };
                    let link = evaluate_artist_link(source_profile, &ym_profile)?;
                    Some((ym_id, link))
                }
            }))
            .await;

            let best = probes
                .into_iter()
                .flatten()
                .max_by(|a, b| a.1.confidence.total_cmp(&b.1.confidence));
            if let Some((ym_id, link)) = best {
                if let Some(ref db) = self.db {
                    db.save_identity_link(&link);
                }
                return Ok(Some((ym_id, link)));
            }
            Ok(None)
        };

        match tokio::time::timeout(Duration::from_millis(3600), work).await {
            Ok(res) => res,
            Err(_) => Err("timeout"),
        }
    }

    async fn fetch_itunes_artist_data(&self, it_id: i64, encoded_id: i64) -> Result<Value> {
        let val = self
            .fetch_itunes(format!("/lookup?id={it_id}&entity=album,song&limit=200"))
            .await?;
        let results = val
            .get("results")
            .and_then(|v| v.as_array())
            .ok_or_else(|| anyhow!("iTunes artist not found"))?;
        let mut artist = CatalogArtist {
            id: encoded_id,
            name: String::new(),
            picture_url: String::new(),
            nb_fan: 0,
            nb_album: 0,
            link: String::new(),
            source: Some("itunes".into()),
            source_label: Some("Apple Music".into()),
            monthly_listeners: None,
            monthly_listeners_label: None,
            monthly_listeners_source: None,
            verified: None,
            native_id: Some(it_id.to_string()),
            followers_count: None,
        };
        let mut albums = Vec::new();
        let mut tracks = Vec::new();
        for r in results {
            match r.get("wrapperType").and_then(|w| w.as_str()).unwrap_or("") {
                "artist" => {
                    artist.name = r
                        .get("artistName")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    artist.link = r
                        .get("artistLinkUrl")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                }
                "collection" => albums.push(Self::normalize_itunes_album(r)),
                "track" => tracks.push(self.normalize_itunes_track(r)),
                _ => {}
            }
        }
        if artist.picture_url.is_empty() {
            artist.picture_url = albums
                .first()
                .map(|a| a.cover_url.clone())
                .unwrap_or_default();
        }
        albums.sort_by(|a, b| b.release_date.cmp(&a.release_date));
        let all_tracks = collapse_same_master_tracks(deduplicate_tracks_smart(tracks));
        let popular: Vec<Track> = all_tracks.iter().take(15).cloned().collect();
        Ok(json!({
            "artist": artist,
            "popularTracks": popular,
            "topTracks": popular,
            "allTracks": all_tracks,
            "tracksMeta": {
                "total": all_tracks.len(),
                "page": 0,
                "perPage": all_tracks.len(),
                "hasMore": false,
                "nextPage": Value::Null,
                "cursor": Value::Null,
                "strategy": "complete"
            },
            "albums": albums,
            "related": []
        }))
    }

    async fn try_linked_enabled_fallback(
        &self,
        source_service: &str,
        source_native: &str,
        requested_id: i64,
        providers: CatalogProviders,
        yandex_fallback: Option<&str>,
    ) -> Option<Value> {
        if providers.ytmusic && source_service != "ytmusic" {
            if let Some(bid) = self.find_linked_artist_native_id(source_service, source_native, "ytmusic") {
                let enc = catalog_providers::encode_ytm_id("artist", &bid);
                if let Ok(mut val) = catalog_providers::fetch_ytmusic_artist(&self.client, self, &bid, enc).await {
                    let linked = self.linked_encoded_artist_ids("ytmusic", &bid, enc, Some(requested_id));
                    Self::attach_artist_identity_meta(&mut val, requested_id, enc, linked, yandex_fallback);
                    return Some(val);
                }
            }
        }
        if providers.soundcloud && source_service != "soundcloud" {
            if let Some(sc_str) = self.find_linked_artist_native_id(source_service, source_native, "soundcloud") {
                if let Ok(sc_id) = sc_str.parse::<i64>() {
                    let enc = encode_sc_id(sc_id);
                    if let Ok(mut val) = catalog_providers::fetch_soundcloud_artist(&self.client, sc_id, enc).await {
                        let linked = self.linked_encoded_artist_ids("soundcloud", &sc_str, enc, Some(requested_id));
                        Self::attach_artist_identity_meta(&mut val, requested_id, enc, linked, yandex_fallback);
                        return Some(val);
                    }
                }
            }
        }
        if providers.itunes && source_service != "itunes" {
            if let Some(it_str) = self.find_linked_artist_native_id(source_service, source_native, "itunes") {
                if let Ok(it_id) = it_str.parse::<i64>() {
                    let enc = encode_itunes_id(it_id);
                    if let Ok(mut val) = self.fetch_itunes_artist_data(it_id, enc).await {
                        let linked = self.linked_encoded_artist_ids("itunes", &it_str, enc, Some(requested_id));
                        Self::attach_artist_identity_meta(&mut val, requested_id, enc, linked, yandex_fallback);
                        return Some(val);
                    }
                }
            }
        }
        None
    }

    pub async fn get_artist(&self, artist_id: &str) -> Result<Value> {
        self.get_artist_with_providers(artist_id, CatalogProviders::default(), None)
            .await
    }

    pub async fn get_artist_with_providers(
        &self,
        artist_id: &str,
        providers: CatalogProviders,
        explicit_source: Option<&str>,
    ) -> Result<Value> {
        let id: i64 = artist_id
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| anyhow!("Invalid artist id"))?;
        let force_source = explicit_source
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        if let Some(ym_id) = decode_ym_id(id) {
            if !providers.yandex && force_source.as_deref() != Some("yandex") {
                if let Some(val) = self
                    .try_linked_enabled_fallback("yandex", &ym_id.to_string(), id, providers, None)
                    .await
                {
                    return Ok(val);
                }
                return Err(anyhow!("Яндекс Музыка отключена в источниках каталога"));
            }
            match self.get_yandex_artist_data(ym_id, Some(id)).await {
                Ok(v) => return Ok(v),
                Err(ym_err) => {
                    if let Some(val) = self
                        .try_linked_enabled_fallback(
                            "yandex",
                            &ym_id.to_string(),
                            id,
                            providers,
                            Some("error"),
                        )
                        .await
                    {
                        return Ok(val);
                    }
                    return Err(ym_err);
                }
            }
        }

        if let Some(sc_id) = decode_sc_id(id) {
            let prefer_ym = providers.yandex && force_source.as_deref() != Some("soundcloud");
            let mut yandex_fallback: Option<&str> = None;
            if prefer_ym {
                if let Some(ym_str) =
                    self.find_linked_artist_native_id("soundcloud", &sc_id.to_string(), "yandex")
                {
                    if let Ok(ym_id) = ym_str.parse::<i64>() {
                        match self.get_yandex_artist_data(ym_id, Some(id)).await {
                            Ok(v) => return Ok(v),
                            Err(_) => yandex_fallback = Some("error"),
                        }
                    }
                }
            }

            let mut val = catalog_providers::fetch_soundcloud_artist(&self.client, sc_id, id).await?;
            if let (Some(ref db), Some(name)) =
                (&self.db, val.pointer("/artist/name").and_then(Value::as_str))
            {
                let link = val.pointer("/artist/link").and_then(Value::as_str).unwrap_or("");
                db.upsert_entity_identity(&catalog_providers::sc_identity_entry(sc_id, name, link));
            }

            if prefer_ym && yandex_fallback.is_none() {
                let name = val
                    .pointer("/artist/name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let link = val
                    .pointer("/artist/link")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let verified = val
                    .pointer("/artist/verified")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let followers = val.pointer("/artist/followers_count").and_then(Value::as_u64);
                let sc_tracks: Vec<Track> = val
                    .get("allTracks")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| serde_json::from_value::<Track>(v.clone()).ok())
                            .collect()
                    })
                    .unwrap_or_default();
                let mut ext_urls = soundcloud::fetch_user_web_profiles(&self.client, sc_id).await;
                if !link.is_empty() {
                    ext_urls.push(link);
                }
                let sc_profile = ArtistIdentityProfile {
                    service: "soundcloud".into(),
                    native_id: sc_id.to_string(),
                    encoded_id: id,
                    name,
                    external_urls: ext_urls,
                    trusted_outgoing_urls: vec![],
                    tracks: sc_tracks,
                    album_titles: vec![],
                    verified,
                    followers,
                    monthly_listeners: None,
                };
                match self.confirm_yandex_match_for_profile(&sc_profile).await {
                    Ok(Some((ym_id, _))) => {
                        if let Ok(ym_val) = self.get_yandex_artist_data(ym_id, Some(id)).await {
                            return Ok(ym_val);
                        }
                        yandex_fallback = Some("error");
                    }
                    Err(reason) => yandex_fallback = Some(reason),
                    Ok(None) => {}
                }
            }

            let linked = self.linked_encoded_artist_ids("soundcloud", &sc_id.to_string(), id, Some(id));
            Self::attach_artist_identity_meta(&mut val, id, id, linked, yandex_fallback);
            return Ok(val);
        }

        if is_ytm_id(id) {
            let browse_id = self
                .resolve_ytm_native_id("artist", id)
                .ok_or_else(|| anyhow!("YouTube Music artist identity not cached locally"))?;
            let prefer_ym = providers.yandex && force_source.as_deref() != Some("ytmusic");
            let mut yandex_fallback: Option<&str> = None;

            if prefer_ym {
                if let Some(ym_str) =
                    self.find_linked_artist_native_id("ytmusic", &browse_id, "yandex")
                {
                    if let Ok(ym_id) = ym_str.parse::<i64>() {
                        match self.get_yandex_artist_data(ym_id, Some(id)).await {
                            Ok(v) => return Ok(v),
                            Err(_) => yandex_fallback = Some("error"),
                        }
                    }
                }
            }

            let mut val =
                catalog_providers::fetch_ytmusic_artist(&self.client, self, &browse_id, id).await?;

            if prefer_ym && yandex_fallback.is_none() {
                let name = val
                    .pointer("/artist/name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let link = val
                    .pointer("/artist/link")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let ytm_tracks: Vec<Track> = val
                    .get("popularTracks")
                    .or_else(|| val.get("topTracks"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| serde_json::from_value::<Track>(v.clone()).ok())
                            .collect()
                    })
                    .unwrap_or_default();
                let ytm_albums: Vec<String> = val
                    .get("albums")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|a| a.get("title").and_then(Value::as_str).map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let monthly_listeners = val
                    .pointer("/artist/monthly_listeners")
                    .and_then(Value::as_u64);
                let ytm_profile = ArtistIdentityProfile {
                    service: "ytmusic".into(),
                    native_id: browse_id.clone(),
                    encoded_id: id,
                    name,
                    external_urls: vec![link],
                    trusted_outgoing_urls: vec![],
                    tracks: ytm_tracks,
                    album_titles: ytm_albums,
                    verified: true,
                    followers: None,
                    monthly_listeners,
                };
                match self.confirm_yandex_match_for_profile(&ytm_profile).await {
                    Ok(Some((ym_id, _))) => {
                        if let Ok(ym_val) = self.get_yandex_artist_data(ym_id, Some(id)).await {
                            return Ok(ym_val);
                        }
                        yandex_fallback = Some("error");
                    }
                    Err(reason) => yandex_fallback = Some(reason),
                    Ok(None) => {}
                }
            }

            let linked = self.linked_encoded_artist_ids("ytmusic", &browse_id, id, Some(id));
            Self::attach_artist_identity_meta(&mut val, id, id, linked, yandex_fallback);
            return Ok(val);
        }

        if let Some(it_id) = decode_itunes_id(id) {
            let prefer_ym = providers.yandex && force_source.as_deref() != Some("itunes");
            let mut yandex_fallback: Option<&str> = None;

            if prefer_ym {
                if let Some(ym_str) =
                    self.find_linked_artist_native_id("itunes", &it_id.to_string(), "yandex")
                {
                    if let Ok(ym_id) = ym_str.parse::<i64>() {
                        match self.get_yandex_artist_data(ym_id, Some(id)).await {
                            Ok(v) => return Ok(v),
                            Err(_) => yandex_fallback = Some("error"),
                        }
                    }
                }
            }

            let mut val = self.fetch_itunes_artist_data(it_id, id).await?;

            if prefer_ym && yandex_fallback.is_none() {
                let name = val
                    .pointer("/artist/name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let link = val
                    .pointer("/artist/link")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let it_tracks: Vec<Track> = val
                    .get("allTracks")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| serde_json::from_value::<Track>(v.clone()).ok())
                            .collect()
                    })
                    .unwrap_or_default();
                let it_albums: Vec<String> = val
                    .get("albums")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|a| a.get("title").and_then(Value::as_str).map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let it_profile = ArtistIdentityProfile {
                    service: "itunes".into(),
                    native_id: it_id.to_string(),
                    encoded_id: id,
                    name,
                    external_urls: vec![link],
                    trusted_outgoing_urls: vec![],
                    tracks: it_tracks,
                    album_titles: it_albums,
                    verified: true,
                    followers: None,
                    monthly_listeners: None,
                };
                match self.confirm_yandex_match_for_profile(&it_profile).await {
                    Ok(Some((ym_id, _))) => {
                        if let Ok(ym_val) = self.get_yandex_artist_data(ym_id, Some(id)).await {
                            return Ok(ym_val);
                        }
                        yandex_fallback = Some("error");
                    }
                    Err(reason) => yandex_fallback = Some(reason),
                    Ok(None) => {}
                }
            }

            let linked = self.linked_encoded_artist_ids("itunes", &it_id.to_string(), id, Some(id));
            Self::attach_artist_identity_meta(&mut val, id, id, linked, yandex_fallback);
            return Ok(val);
        }

        // Legacy ID (< YM_ID_OFFSET): only resolve to Yandex via persisted link or proven local discography.
        if providers.yandex && force_source.is_none() {
            if let Some(ym_str) =
                self.find_linked_artist_native_id("deezer", &id.to_string(), "yandex")
            {
                if let Ok(ym_id) = ym_str.parse::<i64>() {
                    if let Ok(v) = self.get_yandex_artist_data(ym_id, Some(id)).await {
                        return Ok(v);
                    }
                }
            }
            if let Some(ref db) = self.db {
                let local_tracks = db.local_artist_tracks(id);
                let saved_albums: Vec<String> = db
                    .get_saved_albums()
                    .into_iter()
                    .filter(|a| a.artist_id == id && !a.title.trim().is_empty())
                    .map(|a| a.title)
                    .collect();
                let local_name = db
                    .get_followed_artists()
                    .into_iter()
                    .find(|a| a.artist_id == id)
                    .map(|a| a.name)
                    .or_else(|| local_tracks.first().map(|t| t.artist.clone()))
                    .unwrap_or_default();
                if !local_name.trim().is_empty() && !local_tracks.is_empty() {
                    let legacy_profile = ArtistIdentityProfile {
                        service: "deezer".into(),
                        native_id: id.to_string(),
                        encoded_id: id,
                        name: local_name,
                        external_urls: vec![],
                        trusted_outgoing_urls: vec![],
                        tracks: local_tracks,
                        album_titles: saved_albums,
                        verified: true,
                        followers: None,
                        monthly_listeners: None,
                    };
                    if let Ok(Some((ym_id, _))) =
                        self.confirm_yandex_match_for_profile(&legacy_profile).await
                    {
                        if let Ok(v) = self.get_yandex_artist_data(ym_id, Some(id)).await {
                            return Ok(v);
                        }
                    }
                }
            }
        }

        Err(anyhow!("Доступны только данные из локальной медиатеки"))
    }

    pub async fn get_artist_tracks_page(
        &self,
        artist_id: &str,
        page: usize,
        page_size: usize,
        cursor: Option<&str>,
    ) -> Result<Value> {
        let id: i64 = artist_id
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| anyhow!("Invalid artist id"))?;
        let clamped = page_size.clamp(20, 100);

        if let Some(ym_id) = decode_ym_id(id) {
            let tv = self
                .fetch_yandex(format!(
                    "/artists/{ym_id}/tracks?page={page}&page-size={clamped}"
                ))
                .await?;
            let total = tv.pointer("/result/pager/total").and_then(Value::as_u64);
            let per_page = tv
                .pointer("/result/pager/perPage")
                .and_then(Value::as_u64)
                .map(|v| v as usize)
                .filter(|&v| v > 0)
                .unwrap_or(clamped);
            let mut raw_tracks = Vec::new();
            let mut raw_len = 0usize;
            if let Some(arr) = tv.pointer("/result/tracks").and_then(Value::as_array) {
                raw_len = arr.len();
                for r in arr {
                    raw_tracks.push(self.normalize_yandex_track(r));
                }
            }
            let tracks = collapse_same_master_tracks(deduplicate_tracks_smart(raw_tracks));
            let fetched_so_far = (page as u64)
                .saturating_mul(per_page as u64)
                .saturating_add(raw_len as u64);
            let has_more = match total {
                Some(tot) => raw_len > 0 && fetched_so_far < tot,
                None => raw_len >= clamped,
            };
            return Ok(json!({
                "artistId": id,
                "tracks": tracks,
                "page": page,
                "perPage": per_page,
                "total": total,
                "hasMore": has_more,
                "nextPage": has_more.then_some(page + 1),
                "nextCursor": Value::Null,
                "strategy": "yandex_pages"
            }));
        }

        if is_ytm_id(id) {
            let cur = cursor.map(str::trim).filter(|s| !s.is_empty());
            let (target, is_cont) = if let Some(c) = cur {
                if let Some(tok) = c.strip_prefix("cont:") {
                    (tok.to_string(), true)
                } else {
                    (c.to_string(), false)
                }
            } else if let Some(bid) = self.get_ytm_artist_songs_browse_id(id) {
                (bid, false)
            } else {
                return Ok(json!({
                    "artistId": id,
                    "tracks": [],
                    "page": page,
                    "perPage": 0,
                    "total": Value::Null,
                    "hasMore": false,
                    "nextPage": Value::Null,
                    "nextCursor": Value::Null,
                    "strategy": "albums_fallback"
                }));
            };
            let fallback_name = self
                .db
                .as_ref()
                .and_then(|db| db.get_entity_identity_by_encoded("artist", id))
                .map(|e| e.display_name)
                .unwrap_or_default();
            let (tracks, next_tok) = catalog_providers::fetch_ytmusic_artist_tracks_page(
                &self.client,
                self,
                &target,
                is_cont,
                &fallback_name,
                id,
            )
            .await?;
            let next_cursor = next_tok.map(|t| format!("cont:{t}"));
            let has_more = next_cursor.is_some();
            return Ok(json!({
                "artistId": id,
                "tracks": collapse_same_master_tracks(deduplicate_tracks_smart(tracks)),
                "page": page,
                "perPage": clamped,
                "total": Value::Null,
                "hasMore": has_more,
                "nextPage": has_more.then_some(page + 1),
                "nextCursor": next_cursor,
                "strategy": "ytm_playlist"
            }));
        }

        if let Some(sc_id) = decode_sc_id(id) {
            if let Some(next_href) = cursor
                .map(str::trim)
                .filter(|s| s.starts_with("https://api-v2.soundcloud.com/"))
            {
                let (tracks, next_cur) =
                    catalog_providers::fetch_soundcloud_artist_tracks_page(&self.client, next_href)
                        .await?;
                let has_more = next_cur.is_some();
                return Ok(json!({
                    "artistId": id,
                    "tracks": collapse_same_master_tracks(deduplicate_tracks_smart(tracks)),
                    "page": page,
                    "perPage": clamped,
                    "total": Value::Null,
                    "hasMore": has_more,
                    "nextPage": has_more.then_some(page + 1),
                    "nextCursor": next_cur,
                    "strategy": "sc_cursor"
                }));
            }
            if page == 0 {
                let tv = soundcloud::fetch_user_tracks(&self.client, sc_id, 50).await?;
                let next_cur = tv
                    .get("next_href")
                    .and_then(Value::as_str)
                    .filter(|s| s.starts_with("https://api-v2.soundcloud.com/"))
                    .map(str::to_string);
                let mut tracks = Vec::new();
                if let Some(arr) = tv.get("collection").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(mut t) = catalog_providers::normalize_sc_track(item) {
                            catalog_providers::promote_sc_own_profile_track(&mut t);
                            tracks.push(t);
                        }
                    }
                }
                let has_more = next_cur.is_some();
                return Ok(json!({
                    "artistId": id,
                    "tracks": collapse_same_master_tracks(deduplicate_tracks_smart(tracks)),
                    "page": 0,
                    "perPage": 50,
                    "total": Value::Null,
                    "hasMore": has_more,
                    "nextPage": has_more.then_some(1usize),
                    "nextCursor": next_cur,
                    "strategy": "sc_cursor"
                }));
            }
            return Ok(json!({
                "artistId": id,
                "tracks": [],
                "page": page,
                "perPage": clamped,
                "total": Value::Null,
                "hasMore": false,
                "nextPage": Value::Null,
                "nextCursor": Value::Null,
                "strategy": "sc_cursor"
            }));
        }

        if decode_itunes_id(id).is_some() {
            return Ok(json!({
                "artistId": id,
                "tracks": [],
                "page": page,
                "perPage": clamped,
                "total": Value::Null,
                "hasMore": false,
                "nextPage": Value::Null,
                "nextCursor": Value::Null,
                "strategy": "complete"
            }));
        }

        Err(anyhow!("Постраничная загрузка треков недоступна для этого ID"))
    }

    pub async fn get_artist_supplements(
        &self,
        artist_id: &str,
        providers: CatalogProviders,
    ) -> Result<Value> {
        let id: i64 = artist_id
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| anyhow!("Invalid artist id"))?;
        let cache_key = format!(
            "{id}:{}:{}:{}",
            providers.yandex as u8, providers.ytmusic as u8, providers.soundcloud as u8
        );
        {
            let mut cache = self.supplements_cache.lock();
            if let Some((val, exp)) = cache.get(&cache_key) {
                if now_ms() < *exp {
                    return Ok(val.clone());
                }
                cache.remove(&cache_key);
            }
        }

        // 1) Build primary artist profile & comprehensive primary track list for ANY source ID.
        let primary_profile: ArtistIdentityProfile = if let Some(ym_id) = decode_ym_id(id) {
            let (brief_res, p0_res, alb_res) = tokio::join!(
                self.fetch_yandex(format!("/artists/{ym_id}/brief-info")),
                self.fetch_yandex(format!("/artists/{ym_id}/tracks?page=0&page-size=50")),
                self.fetch_yandex(format!(
                    "/artists/{ym_id}/direct-albums?page=0&page-size=100&sort-by=year"
                ))
            );
            let brief = brief_res?;
            let artist_raw = brief
                .pointer("/result/artist")
                .ok_or_else(|| anyhow!("Yandex artist missing"))?;
            let norm = self.normalize_yandex_artist(artist_raw);
            let monthly_listeners = brief
                .pointer("/result/stats/lastMonthListeners")
                .and_then(Value::as_u64)
                .filter(|n| *n > 0);
            let trusted_links = Self::yandex_artist_trusted_links(&brief);
            let mut ym_tracks: Vec<Track> = Vec::new();
            if let Some(arr) = brief.pointer("/result/popularTracks").and_then(Value::as_array) {
                for r in arr {
                    ym_tracks.push(self.normalize_yandex_track(r));
                }
            }
            let mut total_tracks = 0u64;
            if let Ok(tv) = p0_res {
                total_tracks = tv
                    .pointer("/result/pager/total")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if let Some(arr) = tv.pointer("/result/tracks").and_then(Value::as_array) {
                    for r in arr {
                        ym_tracks.push(self.normalize_yandex_track(r));
                    }
                }
            }
            // Fetch up to 4 additional pages (250 tracks total) so existing tracks on later pages
            // are never falsely labeled as SoundCloud-unique.
            let extra_pages = ((total_tracks.saturating_sub(1)) / 50).min(4) as usize;
            if extra_pages > 0 {
                let extra_futs = (1..=extra_pages).map(|pg| {
                    self.fetch_yandex(format!("/artists/{ym_id}/tracks?page={pg}&page-size=50"))
                });
                for res in futures_util::future::join_all(extra_futs).await {
                    if let Ok(tv) = res {
                        if let Some(arr) = tv.pointer("/result/tracks").and_then(Value::as_array) {
                            for r in arr {
                                ym_tracks.push(self.normalize_yandex_track(r));
                            }
                        }
                    }
                }
            }
            let mut ym_albums: Vec<String> = Vec::new();
            if let Ok(av) = alb_res {
                if let Some(arr) = av.pointer("/result/albums").and_then(Value::as_array) {
                    for r in arr {
                        if let Some(t) = r.get("title").and_then(Value::as_str) {
                            if !t.trim().is_empty() {
                                ym_albums.push(t.trim().to_string());
                            }
                        }
                    }
                }
            }
            ArtistIdentityProfile {
                service: "yandex".into(),
                native_id: ym_id.to_string(),
                encoded_id: id,
                name: norm.name,
                external_urls: vec![format!("https://music.yandex.ru/artist/{ym_id}")],
                trusted_outgoing_urls: trusted_links,
                tracks: deduplicate_tracks_smart(ym_tracks),
                album_titles: ym_albums,
                verified: true,
                followers: None,
                monthly_listeners,
            }
        } else if is_ytm_id(id) {
            let browse_id = self
                .resolve_ytm_native_id("artist", id)
                .ok_or_else(|| anyhow!("YouTube Music artist identity not cached locally"))?;
            let val =
                catalog_providers::fetch_ytmusic_artist(&self.client, self, &browse_id, id).await?;
            let name = val
                .pointer("/artist/name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let link = val
                .pointer("/artist/link")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let monthly_listeners = val
                .pointer("/artist/monthly_listeners")
                .and_then(Value::as_u64);
            let mut ytm_tracks: Vec<Track> = val
                .get("allTracks")
                .or_else(|| val.get("topTracks"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| serde_json::from_value::<Track>(v.clone()).ok())
                        .collect()
                })
                .unwrap_or_default();
            if let Some(sbid) = self.get_ytm_artist_songs_browse_id(id) {
                if let Ok((more, _)) = catalog_providers::fetch_ytmusic_artist_tracks_page(
                    &self.client,
                    self,
                    &sbid,
                    false,
                    &name,
                    id,
                )
                .await
                {
                    ytm_tracks.extend(more);
                }
            }
            let ytm_albums: Vec<String> = val
                .get("albums")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|a| a.get("title").and_then(Value::as_str).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            ArtistIdentityProfile {
                service: "ytmusic".into(),
                native_id: browse_id,
                encoded_id: id,
                name,
                external_urls: vec![link],
                trusted_outgoing_urls: vec![],
                tracks: deduplicate_tracks_smart(ytm_tracks),
                album_titles: ytm_albums,
                verified: true,
                followers: None,
                monthly_listeners,
            }
        } else if let Some(it_id) = decode_itunes_id(id) {
            let val = self.fetch_itunes_artist_data(it_id, id).await?;
            let name = val
                .pointer("/artist/name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let link = val
                .pointer("/artist/link")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let it_tracks: Vec<Track> = val
                .get("allTracks")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| serde_json::from_value::<Track>(v.clone()).ok())
                        .collect()
                })
                .unwrap_or_default();
            let it_albums: Vec<String> = val
                .get("albums")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|a| a.get("title").and_then(Value::as_str).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            ArtistIdentityProfile {
                service: "itunes".into(),
                native_id: it_id.to_string(),
                encoded_id: id,
                name,
                external_urls: vec![link],
                trusted_outgoing_urls: vec![],
                tracks: it_tracks,
                album_titles: it_albums,
                verified: true,
                followers: None,
                monthly_listeners: None,
            }
        } else if decode_sc_id(id).is_some() {
            return Ok(json!({
                "artistId": id,
                "exclusiveTracks": [],
                "linkedSources": [],
                "sources": {
                    "soundcloud": { "status": "primary" },
                    "ytmusic": { "status": if providers.ytmusic { "skipped" } else { "disabled" } }
                }
            }));
        } else {
            return Ok(json!({
                "artistId": id,
                "exclusiveTracks": [],
                "linkedSources": [],
                "sources": {
                    "soundcloud": { "status": "no_confirmed_profile" },
                    "ytmusic": { "status": "no_confirmed_profile" }
                }
            }));
        };

        let target_key = artist_key(&primary_profile.name);
        if target_key.is_empty() || primary_profile.tracks.is_empty() {
            return Ok(json!({
                "artistId": id,
                "exclusiveTracks": [],
                "linkedSources": [],
                "sources": {
                    "soundcloud": { "status": if providers.soundcloud { "no_confirmed_profile" } else { "disabled" } },
                    "ytmusic": { "status": if providers.ytmusic && primary_profile.service == "yandex" { "no_confirmed_profile" } else { "disabled" } }
                }
            }));
        }

        // Helper: check if an external track from the SAME confirmed artist already exists in primary_tracks.
        let is_in_primary = |ext: &Track| -> bool {
            let ext_ver = classify_version(&ext.title);
            primary_profile.tracks.iter().any(|pt| {
                if match_same_master(pt, ext).is_some() {
                    return true;
                }
                if titles_match_for_master(&pt.title, &ext.title)
                    && versions_compatible(classify_version(&pt.title), ext_ver)
                {
                    let dur_ok = pt.duration_sec <= 0.0
                        || ext.duration_sec <= 0.0
                        || (pt.duration_sec - ext.duration_sec).abs() <= 8.0;
                    if dur_ok {
                        return true;
                    }
                }
                false
            })
        };

        // 2) SoundCloud supplement check (runs for Yandex, YTM, and iTunes cards).
        let sc_fut = async {
            if !providers.soundcloud {
                return (vec![], vec![], json!({ "status": "disabled" }), false);
            }
            let sc_work = async {
                struct ScCandidateInfo {
                    raw_id: i64,
                    artist: CatalogArtist,
                    desc_urls: Vec<String>,
                    direct_link: bool,
                    persisted: bool,
                }
                let mut candidates: Vec<ScCandidateInfo> = Vec::new();
                let mut seen_sc_ids: HashSet<i64> = HashSet::new();
                let mut had_search_error = false;

                // a) Persisted SoundCloud link in DB
                if let Some(sc_str) = self.find_linked_artist_native_id(
                    &primary_profile.service,
                    &primary_profile.native_id,
                    "soundcloud",
                ) {
                    if let Ok(sc_raw_id) = sc_str.parse::<i64>() {
                        if let Ok(raw_user) = soundcloud::fetch_user(&self.client, sc_raw_id).await {
                            if let Some(a) = catalog_providers::normalize_sc_artist(&raw_user) {
                                seen_sc_ids.insert(sc_raw_id);
                                candidates.push(ScCandidateInfo {
                                    raw_id: sc_raw_id,
                                    artist: a,
                                    desc_urls: catalog_providers::sc_user_description_urls(&raw_user),
                                    direct_link: false,
                                    persisted: true,
                                });
                            }
                        }
                    }
                }

                // b) Direct SoundCloud URLs listed on the primary artist's official links
                let sc_direct_urls: Vec<String> = primary_profile
                    .trusted_outgoing_urls
                    .iter()
                    .filter(|u| u.to_ascii_lowercase().contains("soundcloud.com/"))
                    .take(2)
                    .cloned()
                    .collect();
                for url in sc_direct_urls {
                    if let Ok(raw_user) = soundcloud::resolve_public_url(&self.client, &url).await {
                        if raw_user.get("kind").and_then(Value::as_str) == Some("user") {
                            if let Some(a) = catalog_providers::normalize_sc_artist(&raw_user) {
                                if let Some(sc_raw_id) = decode_sc_id(a.id) {
                                    if seen_sc_ids.insert(sc_raw_id) {
                                        candidates.push(ScCandidateInfo {
                                            raw_id: sc_raw_id,
                                            artist: a,
                                            desc_urls: catalog_providers::sc_user_description_urls(&raw_user),
                                            direct_link: true,
                                            persisted: false,
                                        });
                                    } else if let Some(existing) =
                                        candidates.iter_mut().find(|c| c.raw_id == sc_raw_id)
                                    {
                                        existing.direct_link = true;
                                    }
                                }
                            }
                        }
                    }
                }

                // c) Search SoundCloud users by artist name
                match soundcloud::search_users_catalog(&self.client, &primary_profile.name, 8).await {
                    Ok(uval) => {
                        if let Some(arr) = uval.get("collection").and_then(Value::as_array) {
                            for raw_user in arr {
                                let track_count =
                                    raw_user.get("track_count").and_then(Value::as_i64).unwrap_or(0);
                                let verified =
                                    raw_user.get("verified").and_then(Value::as_bool).unwrap_or(false);
                                if track_count <= 0 && !verified {
                                    continue;
                                }
                                let Some(a) = catalog_providers::normalize_sc_artist(raw_user) else {
                                    continue;
                                };
                                let Some(sc_raw_id) = decode_sc_id(a.id) else {
                                    continue;
                                };
                                if artist_key(&a.name) != target_key && !verified {
                                    continue;
                                }
                                if !verified && is_reupload_account_hint(&a.name, &a.link) {
                                    continue;
                                }
                                if seen_sc_ids.insert(sc_raw_id) {
                                    candidates.push(ScCandidateInfo {
                                        raw_id: sc_raw_id,
                                        artist: a,
                                        desc_urls: catalog_providers::sc_user_description_urls(raw_user),
                                        direct_link: false,
                                        persisted: false,
                                    });
                                }
                            }
                        }
                    }
                    Err(_) => had_search_error = true,
                }

                // Relative follower filter: drop tiny copycat accounts when a major account exists.
                let max_followers = candidates
                    .iter()
                    .filter(|c| artist_key(&c.artist.name) == target_key || c.direct_link)
                    .filter_map(|c| c.artist.followers_count)
                    .max()
                    .unwrap_or(0);
                candidates.retain(|c| {
                    if c.direct_link || c.persisted || c.artist.verified == Some(true) {
                        return true;
                    }
                    let fol = c.artist.followers_count.unwrap_or(0);
                    if max_followers >= 5_000 && fol < 500 && fol.saturating_mul(20) < max_followers {
                        return false;
                    }
                    true
                });

                candidates.sort_by(|a, b| {
                    b.direct_link
                        .cmp(&a.direct_link)
                        .then_with(|| b.persisted.cmp(&a.persisted))
                        .then_with(|| {
                            b.artist
                                .verified
                                .unwrap_or(false)
                                .cmp(&a.artist.verified.unwrap_or(false))
                        })
                        .then_with(|| {
                            b.artist
                                .followers_count
                                .unwrap_or(0)
                                .cmp(&a.artist.followers_count.unwrap_or(0))
                        })
                });
                candidates.truncate(4);

                if candidates.is_empty() {
                    let st = if had_search_error {
                        "error"
                    } else {
                        "no_confirmed_profile"
                    };
                    return (vec![], vec![], json!({ "status": st }), had_search_error);
                }

                let probed = futures_util::future::join_all(candidates.into_iter().map(|cand| {
                    let primary_ref = &primary_profile;
                    async move {
                        let (tracks_res, web_profiles) = tokio::join!(
                            soundcloud::fetch_user_tracks(&self.client, cand.raw_id, 50),
                            soundcloud::fetch_user_web_profiles(&self.client, cand.raw_id)
                        );
                        let tv = tracks_res.ok()?;
                        let sc_tracks: Vec<Track> = tv
                            .get("collection")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(catalog_providers::normalize_sc_track)
                                    .map(|mut t| {
                                        catalog_providers::promote_sc_own_profile_track(&mut t);
                                        t
                                    })
                                    .filter(|t| t.release_tier.as_deref() != Some("unverified"))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let mut ext_urls = web_profiles;
                        ext_urls.extend(cand.desc_urls.clone());
                        if !cand.artist.link.is_empty() {
                            ext_urls.push(cand.artist.link.clone());
                        }
                        let sc_profile = ArtistIdentityProfile {
                            service: "soundcloud".into(),
                            native_id: cand.raw_id.to_string(),
                            encoded_id: cand.artist.id,
                            name: cand.artist.name.clone(),
                            external_urls: ext_urls,
                            trusted_outgoing_urls: vec![],
                            tracks: sc_tracks.clone(),
                            album_titles: vec![],
                            verified: cand.artist.verified.unwrap_or(false),
                            followers: cand.artist.followers_count,
                            monthly_listeners: None,
                        };
                        let link = evaluate_artist_link(primary_ref, &sc_profile)?;
                        Some((link, cand, sc_tracks))
                    }
                }))
                .await;

                let mut confirmed: Vec<_> = probed.into_iter().flatten().collect();
                if confirmed.is_empty() {
                    let st = if had_search_error {
                        "error"
                    } else {
                        "no_confirmed_profile"
                    };
                    return (vec![], vec![], json!({ "status": st }), had_search_error);
                }
                confirmed.sort_by(|a, b| {
                    b.1.direct_link
                        .cmp(&a.1.direct_link)
                        .then_with(|| {
                            b.1.artist
                                .verified
                                .unwrap_or(false)
                                .cmp(&a.1.artist.verified.unwrap_or(false))
                        })
                        .then_with(|| {
                            b.1.artist
                                .followers_count
                                .unwrap_or(0)
                                .cmp(&a.1.artist.followers_count.unwrap_or(0))
                        })
                        .then_with(|| b.0.confidence.total_cmp(&a.0.confidence))
                });

                let mut sc_exclusives: Vec<Track> = Vec::new();
                let mut sc_links_out: Vec<Value> = Vec::new();
                let mut total_profile_tracks = 0usize;
                let mut primary_sc_meta: Option<(String, String, f64, Value)> = None;

                for (idx, (link, cand, sc_tracks)) in confirmed.into_iter().enumerate() {
                    // Only pull supplementary tracks from the primary confirmed SoundCloud profile
                    // (plus any explicitly direct-linked or verified official account) so smaller
                    // unverified mirror/fan accounts never pollute the supplements section.
                    let is_authoritative_sc =
                        idx == 0 || cand.direct_link || cand.artist.verified == Some(true);
                    if !is_authoritative_sc {
                        continue;
                    }
                    if let Some(ref db) = self.db {
                        db.save_identity_link(&link);
                        db.upsert_entity_identity(&catalog_providers::sc_identity_entry(
                            cand.raw_id,
                            &cand.artist.name,
                            &cand.artist.link,
                        ));
                    }
                    let evidence: Value =
                        serde_json::from_str(&link.evidence_json).unwrap_or_else(|_| json!([]));
                    sc_links_out.push(json!({
                        "service": "soundcloud",
                        "source_label": "SoundCloud",
                        "artist_id": cand.artist.id,
                        "name": cand.artist.name,
                        "link": cand.artist.link,
                        "followers": cand.artist.followers_count,
                        "confidence": link.confidence,
                        "evidence": evidence
                    }));
                    total_profile_tracks += sc_tracks.len();
                    if primary_sc_meta.is_none() {
                        primary_sc_meta = Some((
                            cand.artist.link.clone(),
                            cand.artist.name.clone(),
                            link.confidence,
                            evidence,
                        ));
                    }
                    for t in sc_tracks {
                        if is_in_primary(&t) {
                            continue;
                        }
                        let dup = sc_exclusives.iter().any(|e| {
                            match_same_master(e, &t).is_some()
                                || (titles_match_for_master(&e.title, &t.title)
                                    && versions_compatible(
                                        classify_version(&e.title),
                                        classify_version(&t.title),
                                    ))
                        });
                        if !dup {
                            sc_exclusives.push(t);
                            if sc_exclusives.len() >= 24 {
                                break;
                            }
                        }
                    }
                }

                let (profile_url, profile_name, confidence, evidence) =
                    primary_sc_meta.unwrap_or_else(|| (String::new(), String::new(), 0.0, json!([])));
                let status = if sc_exclusives.is_empty() {
                    "no_unique_tracks"
                } else {
                    "ok"
                };
                let report = json!({
                    "status": status,
                    "profileUrl": profile_url,
                    "profileName": profile_name,
                    "confidence": confidence,
                    "evidence": evidence,
                    "totalProfileTracks": total_profile_tracks,
                    "uniqueCount": sc_exclusives.len()
                });
                (sc_exclusives, sc_links_out, report, false)
            };

            match tokio::time::timeout(Duration::from_millis(7000), sc_work).await {
                Ok(res) => res,
                Err(_) => (vec![], vec![], json!({ "status": "timeout" }), true),
            }
        };

        // 3) Optional YTM supplement check when primary is Yandex
        let ytm_fut = async {
            if primary_profile.service != "yandex" {
                return (
                    vec![],
                    vec![],
                    json!({ "status": if primary_profile.service == "ytmusic" { "primary" } else { "skipped" } }),
                    false,
                );
            }
            if !providers.ytmusic {
                return (vec![], vec![], json!({ "status": "disabled" }), false);
            }
            let ytm_work = async {
                let persisted_bid = self.find_linked_artist_native_id(
                    "yandex",
                    &primary_profile.native_id,
                    "ytmusic",
                );
                let cand_bid = if let Some(bid) = persisted_bid {
                    Some((bid.clone(), catalog_providers::encode_ytm_id("artist", &bid)))
                } else {
                    let res = catalog_providers::search_ytmusic(
                        &self.client,
                        self,
                        &primary_profile.name,
                        "artists",
                        0,
                    )
                    .await;
                    if res.status == "error" {
                        return (vec![], vec![], json!({ "status": "error" }), true);
                    }
                    res.artists
                        .into_iter()
                        .find(|a| artist_key(&a.name) == target_key)
                        .and_then(|a| a.native_id.map(|bid| (bid, a.id)))
                };
                let Some((bid, enc_id)) = cand_bid else {
                    return (
                        vec![],
                        vec![],
                        json!({ "status": "no_confirmed_profile" }),
                        false,
                    );
                };
                let Ok(detail) =
                    catalog_providers::fetch_ytmusic_artist(&self.client, self, &bid, enc_id).await
                else {
                    return (vec![], vec![], json!({ "status": "error" }), true);
                };
                let ytm_name = detail
                    .pointer("/artist/name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let ytm_link = detail
                    .pointer("/artist/link")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let ytm_tracks: Vec<Track> = detail
                    .get("popularTracks")
                    .or_else(|| detail.get("topTracks"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| serde_json::from_value::<Track>(v.clone()).ok())
                            .filter(|t| t.release_tier.as_deref() != Some("unverified"))
                            .collect()
                    })
                    .unwrap_or_default();
                let ytm_albums: Vec<String> = detail
                    .get("albums")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|a| a.get("title").and_then(Value::as_str).map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let ytm_profile = ArtistIdentityProfile {
                    service: "ytmusic".into(),
                    native_id: bid.clone(),
                    encoded_id: enc_id,
                    name: ytm_name.clone(),
                    external_urls: vec![ytm_link.clone()],
                    trusted_outgoing_urls: vec![],
                    tracks: ytm_tracks.clone(),
                    album_titles: ytm_albums,
                    verified: true,
                    followers: None,
                    monthly_listeners: detail
                        .pointer("/artist/monthly_listeners")
                        .and_then(Value::as_u64),
                };
                let Some(link) = evaluate_artist_link(&primary_profile, &ytm_profile) else {
                    return (
                        vec![],
                        vec![],
                        json!({ "status": "no_confirmed_profile" }),
                        false,
                    );
                };
                if let Some(ref db) = self.db {
                    db.save_identity_link(&link);
                }
                let evidence: Value =
                    serde_json::from_str(&link.evidence_json).unwrap_or_else(|_| json!([]));
                let mut uniq = Vec::new();
                for t in ytm_tracks {
                    if !is_in_primary(&t) && !uniq.iter().any(|u| match_same_master(u, &t).is_some()) {
                        uniq.push(t);
                        if uniq.len() >= 10 {
                            break;
                        }
                    }
                }
                let st = if uniq.is_empty() {
                    "no_unique_tracks"
                } else {
                    "ok"
                };
                (
                    uniq,
                    vec![json!({
                        "service": "ytmusic",
                        "source_label": "YouTube Music",
                        "artist_id": enc_id,
                        "name": ytm_name,
                        "link": ytm_link,
                        "confidence": link.confidence,
                        "evidence": evidence
                    })],
                    json!({
                        "status": st,
                        "profileUrl": ytm_link,
                        "confidence": link.confidence,
                        "evidence": evidence
                    }),
                    false,
                )
            };
            match tokio::time::timeout(Duration::from_millis(4500), ytm_work).await {
                Ok(res) => res,
                Err(_) => (vec![], vec![], json!({ "status": "timeout" }), true),
            }
        };

        let ((sc_tracks, sc_links, sc_report, sc_transient_err), (ytm_tracks, ytm_links, ytm_report, ytm_transient_err)) =
            tokio::join!(sc_fut, ytm_fut);

        let mut all_exclusives: Vec<Track> = sc_tracks;
        for t in ytm_tracks {
            if !all_exclusives.iter().any(|e| match_same_master(e, &t).is_some()) {
                all_exclusives.push(t);
            }
        }
        let mut linked_sources = sc_links;
        linked_sources.extend(ytm_links);

        let out = json!({
            "artistId": id,
            "exclusiveTracks": all_exclusives,
            "linkedSources": linked_sources,
            "sources": {
                "soundcloud": sc_report,
                "ytmusic": ytm_report
            }
        });

        // Never cache transient errors or timeouts.
        if !sc_transient_err && !ytm_transient_err {
            let mut cache = self.supplements_cache.lock();
            if cache.len() >= 200 {
                let now = now_ms();
                cache.retain(|_, (_, exp)| *exp > now);
                if cache.len() >= 200 {
                    cache.clear();
                }
            }
            cache.insert(cache_key, (out.clone(), now_ms() + CACHE_TTL_MS));
        }

        Ok(out)
    }

    pub async fn get_album(&self, album_id: &str) -> Result<Value> {
        let id: i64 = album_id
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| anyhow!("Invalid album id"))?;

        if let Some(ym_id) = decode_ym_id(id) {
            let val = self
                .fetch_yandex(format!("/albums/{ym_id}/with-tracks"))
                .await?;
            let raw = val
                .get("result")
                .ok_or_else(|| anyhow!("Yandex album not found"))?;
            let album = self.normalize_yandex_album(raw);
            let mut tracks = Vec::new();
            if let Some(vols) = raw.get("volumes").and_then(|v| v.as_array()) {
                for (disc_idx, vol) in vols.iter().enumerate() {
                    if let Some(arr) = vol.as_array() {
                        for (pos_idx, item) in arr.iter().enumerate() {
                            let mut t = self.normalize_yandex_track(item);
                            if t.album_id <= 0 {
                                t.album_id = album.id;
                            }
                            if t.album.is_empty() {
                                t.album = album.title.clone();
                            }
                            if t.cover_url.is_empty() {
                                t.cover_url = album.cover_url.clone();
                            }
                            if t.artist.is_empty() {
                                t.artist = album.artist.clone();
                                t.artist_id = album.artist_id;
                            }
                            t.disc_number = Some((disc_idx + 1) as i64);
                            t.track_position = Some((pos_idx + 1) as i64);
                            tracks.push(t);
                        }
                    }
                }
            }
            return Ok(json!({ "album": album, "tracks": tracks }));
        }

        if is_ytm_id(id) {
            let browse_id = self
                .resolve_ytm_native_id("album", id)
                .ok_or_else(|| anyhow!("YouTube Music album identity not cached locally"))?;
            return catalog_providers::fetch_ytmusic_album(&self.client, self, &browse_id, id)
                .await;
        }

        if let Some(it_id) = decode_itunes_id(id) {
            let val = self
                .fetch_itunes(format!("/lookup?id={it_id}&entity=song&limit=200"))
                .await?;
            let arr = val
                .get("results")
                .and_then(|v| v.as_array())
                .ok_or_else(|| anyhow!("iTunes album not found"))?;
            let album = arr
                .iter()
                .find(|r| r.get("wrapperType").and_then(|w| w.as_str()) == Some("collection"))
                .map(Self::normalize_itunes_album)
                .ok_or_else(|| anyhow!("iTunes album missing"))?;
            let tracks: Vec<Track> = arr
                .iter()
                .filter(|r| r.get("wrapperType").and_then(|w| w.as_str()) == Some("track"))
                .map(|r| {
                    let mut t = self.normalize_itunes_track(r);
                    if t.cover_url.is_empty() {
                        t.cover_url = album.cover_url.clone();
                    }
                    t
                })
                .collect();
            return Ok(json!({ "album": album, "tracks": tracks }));
        }

        Err(anyhow!("Доступны только данные из локальной медиатеки"))
    }

    pub async fn get_track(&self, raw_id: &str) -> Result<Track> {
        let trimmed = raw_id.trim();
        if let Some(rest) = trimmed.strip_prefix("ym:") {
            let num: i64 = rest
                .parse()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| anyhow!("Invalid Yandex track id"))?;
            let val = self.fetch_yandex(format!("/tracks/{num}")).await?;
            let raw = val
                .pointer("/result/0")
                .or_else(|| val.get("result"))
                .ok_or_else(|| anyhow!("Yandex track not found"))?;
            return Ok(self.normalize_yandex_track(raw));
        }
        if let Some(rest) = trimmed.strip_prefix("it:") {
            let num: i64 = rest
                .parse()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| anyhow!("Invalid iTunes track id"))?;
            let val = self.fetch_itunes(format!("/lookup?id={num}")).await?;
            let raw = val
                .pointer("/results/0")
                .ok_or_else(|| anyhow!("iTunes track not found"))?;
            return Ok(self.normalize_itunes_track(raw));
        }
        if let Some(rest) = trimmed.strip_prefix("yt:") {
            return catalog_providers::fetch_ytmusic_track(&self.client, rest).await;
        }
        if let Some(rest) = trimmed.strip_prefix("sc:") {
            let num: i64 = rest
                .parse()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| anyhow!("Invalid SoundCloud track id"))?;
            let raw = soundcloud::fetch_track_by_id(&self.client, num).await?;
            return catalog_providers::normalize_sc_track(&raw)
                .ok_or_else(|| anyhow!("SoundCloud track not found"));
        }
        let clean = trimmed.strip_prefix("dz:").unwrap_or(trimmed);
        let num: i64 = clean
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| anyhow!("Invalid track id"))?;
        let raw = self.fetch_deezer(&format!("/track/{num}")).await?;
        Ok(self.normalize_deezer_track(&raw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_id_namespacing_roundtrip() {
        assert_eq!(decode_ym_id(encode_ym_id(5880813)), Some(5880813));
        assert_eq!(decode_itunes_id(encode_itunes_id(1440857781)), Some(1440857781));
        assert_eq!(decode_ym_id(4050205), None);
        assert_eq!(decode_itunes_id(encode_ym_id(5880813)), None);
        assert_eq!(decode_ym_id(encode_itunes_id(1440857781)), None);
    }

    #[test]
    fn test_the_weeknd_not_in_ru_index() {
        let client = reqwest::Client::new();
        let catalog = CatalogService::new(client);
        assert!(!catalog.is_known_ru_artist(4050205), "The Weeknd must not be classified as Russian");
        assert!(catalog.is_known_ru_artist(14277587), "Big Baby Tape should be Russian");
    }

    #[test]
    fn test_yandex_track_normalization_preserves_contributors_and_meta() {
        let client = reqwest::Client::new();
        let catalog = CatalogService::new(client);
        let raw = json!({
            "id": 116716108,
            "title": "Baby",
            "durationMs": 186000,
            "explicit": true,
            "available": true,
            "r128": { "i": -9.54 },
            "lyricsInfo": { "hasAvailableSyncLyrics": true, "hasAvailableTextLyrics": false },
            "artists": [
                { "id": 23491164, "name": "Huzzy Buzzy" },
                { "id": 5701276, "name": "Big Baby Tape" }
            ],
            "albums": [{
                "id": 27104339,
                "title": "Baby",
                "genre": "rusrap",
                "year": 2023,
                "likesCount": 2746,
                "coverUri": "avatars.yandex.net/get-music-content/9837405/abc/%%",
                "trackPosition": { "volume": 1, "index": 1 }
            }]
        });
        let t = catalog.normalize_yandex_track(&raw);
        assert_eq!(t.id, "ym:116716108");
        assert_eq!(t.source, "yandex");
        assert_eq!(t.contributors.len(), 2);
        assert_eq!(t.contributors[1].name, "Big Baby Tape");
        assert_eq!(t.cover_url, "https://avatars.yandex.net/get-music-content/9837405/abc/600x600");
        assert!(t.is_explicit);
        assert_eq!(t.duration_sec, 186.0);
        let meta = catalog.get_track_meta(&t.id).expect("meta stored");
        assert_eq!(meta.genre, "rusrap");
        assert_eq!(meta.likes_count, 2746);
        assert_eq!(meta.loudness_lufs, Some(-9.54));
        assert_eq!(meta.has_lyrics, Some(true));
        assert!(catalog.is_known_ru_artist(t.artist_id), "rusrap artist auto-marked RU");
    }

    #[test]
    fn editorial_home_filters_dislikes_and_duplicate_masters() {
        let catalog = CatalogService::new(reqwest::Client::new());
        let profile = UserProfile {
            disliked_track_ids: vec!["ym:1".into()],
            disliked_artist_ids: vec![5],
            ..Default::default()
        };
        let tracks = (1..=5).map(|id| Track {
            id: format!("ym:{id}"), title: format!("Title {id}"), artist_id: id,
            isrc: if id == 2 || id == 3 { "same".into() } else { String::new() },
            contributors: if id == 4 { vec![Contributor { id: 5, name: "Guest".into() }] } else { vec![] },
            ..Default::default()
        }).collect();
        let feed = catalog.editorial_feed(0, &profile, tracks);
        assert_eq!(feed["tracks"].as_array().unwrap().len(), 1);
        assert_eq!(feed["tracks"][0]["id"], "ym:2");
        assert_eq!(feed["personalized"], false);
    }

    #[test]
    fn likes_and_track_counts_are_not_listener_counts() {
        let catalog = CatalogService::new(reqwest::Client::new());
        for likes in [0, 500] {
            let artist = catalog.normalize_yandex_artist(&json!({
                "id":12, "name":"Solo", "counts":{"tracks":200}, "likesCount":likes
            }));
            assert_eq!(artist.nb_fan, 0);
        }
    }

    #[test]
    fn test_itunes_track_normalization() {
        let client = reqwest::Client::new();
        let catalog = CatalogService::new(client);
        let raw = json!({
            "trackId": 1699712650,
            "artistId": 549236696,
            "artistName": "Travis Scott",
            "collectionId": 1699712635,
            "collectionName": "UTOPIA",
            "trackName": "FE!N (feat. Playboi Carti)",
            "artworkUrl100": "https://is1-ssl.mzstatic.com/image/thumb/100x100bb.jpg",
            "trackTimeMillis": 191700,
            "primaryGenreName": "Hip-Hop/Rap",
            "trackExplicitness": "explicit",
            "releaseDate": "2023-07-28T07:00:00Z"
        });
        let t = catalog.normalize_itunes_track(&raw);
        assert_eq!(t.id, "it:1699712650");
        assert_eq!(t.source, "itunes");
        assert!(t.cover_url.contains("600x600bb"));
        assert!(t.is_explicit);
        assert_eq!(decode_itunes_id(t.artist_id), Some(549236696));
    }
}
