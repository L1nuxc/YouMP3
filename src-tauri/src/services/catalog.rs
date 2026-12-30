use crate::models::{Contributor, Track, UserProfile};
use crate::utils::artist_search::{
    alternate_layout, artist_key, edit_distance, fold_yo, resolve_alias, search_terms,
    transliterate,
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
    if id > ITUNES_ID_OFFSET {
        Some(id - ITUNES_ID_OFFSET)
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogArtist {
    pub id: i64,
    pub name: String,
    pub picture_url: String,
    pub nb_fan: i64,
    pub nb_album: i64,
    pub link: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
}

impl CatalogService {
    pub fn new(client: Client) -> Arc<Self> {
        Arc::new(Self {
            client,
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
        })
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
        Track {
            id,
            source: "itunes".to_string(),
            deezer_id: 0,
            title: raw
                .get("trackName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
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
        if let Some(ym_id) = decode_ym_id(id) {
            if let Ok(val) = self.fetch_yandex(format!("/artists/{ym_id}/brief-info")).await {
                let mut seen = HashSet::new();
                let artists: Vec<CatalogArtist> = val
                    .pointer("/result/similarArtists")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|r| self.normalize_yandex_artist(r))
                            .filter(|a| a.id > 0 && !a.name.is_empty() && seen.insert(a.id))
                            .take(12)
                            .collect()
                    })
                    .unwrap_or_default();
                if !artists.is_empty() {
                    return Ok(json!({ "artists": artists }));
                }
            }
            return Ok(json!({ "artists": [] }));
        }
        if decode_itunes_id(id).is_some() {
            return Ok(json!({ "artists": [] }));
        }
        let val = self
            .fetch_deezer(format!("/artist/{id}/related?limit=10"))
            .await
            .unwrap_or_else(|_| json!({ "data": [] }));
        let mut seen = HashSet::new();
        let artists: Vec<CatalogArtist> = val
            .get("data")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(Self::normalize_deezer_artist)
                    .filter(|a| a.id > 0 && !a.name.is_empty() && seen.insert(a.id))
                    .collect()
            })
            .unwrap_or_default();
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
        let fetch_limit = limit.max(10);
        let Ok(res) = self
            .fetch_deezer(&format!("/artist/{artist_id}/top?limit={fetch_limit}"))
            .await
        else {
            return vec![];
        };
        res.get("data")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().take(limit).cloned().collect())
            .unwrap_or_default()
    }

    pub fn normalize_any_track(&self, raw: &Value) -> Track {
        if raw.get("durationMs").is_some() || raw.get("albums").is_some() {
            self.normalize_yandex_track(raw)
        } else if raw.get("trackId").is_some() {
            self.normalize_itunes_track(raw)
        } else {
            self.normalize_deezer_track(raw)
        }
    }

    pub fn normalize_any_artist(&self, raw: &Value) -> CatalogArtist {
        if raw.get("cover").is_some() || raw.get("counts").is_some() {
            self.normalize_yandex_artist(raw)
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
        if decode_itunes_id(artist_id).is_some() {
            return vec![];
        }
        self.fetch_deezer(format!("/artist/{artist_id}/related?limit={limit}"))
            .await
            .ok()
            .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
            .map(|arr| arr.iter().map(Self::normalize_deezer_artist).collect())
            .unwrap_or_default()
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
        if decode_itunes_id(artist_id).is_some() {
            return vec![];
        }
        self.fetch_deezer(format!("/artist/{artist_id}/albums?limit={limit}"))
            .await
            .ok()
            .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
            .map(|arr| arr.iter().map(Self::normalize_deezer_album).collect())
            .unwrap_or_default()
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
        if decode_itunes_id(artist_id).is_some() {
            return None;
        }
        let raw = self
            .fetch_deezer(format!("/artist/{artist_id}"))
            .await
            .ok()?;
        Some(Self::normalize_deezer_artist(&raw))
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
    ) -> Result<(Vec<Track>, Vec<CatalogArtist>, Vec<CatalogAlbum>)> {
        let encoded = urlencoding::encode(q.trim());
        let data = self
            .fetch_yandex(format!("/search?type=all&text={encoded}&page=0"))
            .await?;
        let k = kind.to_lowercase();
        let want_t = matches!(k.as_str(), "all" | "tracks" | "track");
        let want_a = matches!(k.as_str(), "all" | "artists" | "artist");
        let want_al = matches!(k.as_str(), "all" | "albums" | "album");

        let tracks = if want_t {
            data.pointer("/result/tracks/results")
                .and_then(|v| v.as_array())
                .map(|arr| {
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
            data.pointer("/result/artists/results")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|r| self.normalize_yandex_artist(r))
                        .filter(|a| {
                            !a.name.is_empty()
                        })
                        .collect()
                })
                .unwrap_or_default()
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
        Ok((tracks, artists, albums))
    }

    async fn search_itunes_supplement(
        &self,
        q: &str,
        kind: &str,
    ) -> (Vec<Track>, Vec<CatalogAlbum>) {
        let encoded = urlencoding::encode(q.trim());
        let k = kind.to_lowercase();
        let want_t = matches!(k.as_str(), "all" | "tracks" | "track");
        let want_al = matches!(k.as_str(), "all" | "albums" | "album");

        let (t_res, al_res) = tokio::join!(
            async {
                if want_t {
                    self.fetch_itunes(format!(
                        "/search?term={encoded}&country=KZ&entity=song&limit=12"
                    ))
                    .await
                    .ok()
                } else {
                    None
                }
            },
            async {
                if want_al {
                    self.fetch_itunes(format!(
                        "/search?term={encoded}&country=KZ&entity=album&limit=10"
                    ))
                    .await
                    .ok()
                } else {
                    None
                }
            }
        );

        let tracks = t_res
            .and_then(|v| v.get("results").and_then(|r| r.as_array()).cloned())
            .map(|arr| {
                arr.iter()
                    .filter(|r| r.get("wrapperType").and_then(|w| w.as_str()) == Some("track"))
                    .map(|r| self.normalize_itunes_track(r))
                    .filter(|t| !t.title.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let albums = al_res
            .and_then(|v| v.get("results").and_then(|r| r.as_array()).cloned())
            .map(|arr| {
                arr.iter()
                    .filter(|r| r.get("wrapperType").and_then(|w| w.as_str()) == Some("collection"))
                    .map(Self::normalize_itunes_album)
                    .filter(|a| !a.title.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        (tracks, albums)
    }

    async fn search_variants(
        &self,
        query: &str,
        kind: &str,
    ) -> Result<(Vec<Track>, Vec<CatalogArtist>, Vec<CatalogAlbum>)> {
        let q = query.trim();
        if q.is_empty() {
            return Ok((vec![], vec![], vec![]));
        }
        let alias = resolve_alias(q);
        let search_q = if !alias.is_empty() && alias != q {
            alias.as_str()
        } else {
            q
        };

        let (ym_primary, ym_alias, (it_tracks, it_albums)) = tokio::join!(
            self.search_yandex_all(q, kind),
            async {
                if search_q != q {
                    self.search_yandex_all(search_q, kind).await.ok()
                } else {
                    None
                }
            },
            self.search_itunes_supplement(search_q, kind)
        );

        let mut track_map: HashMap<String, Track> = HashMap::new();
        let mut artist_map: HashMap<i64, CatalogArtist> = HashMap::new();
        let mut album_map: HashMap<i64, CatalogAlbum> = HashMap::new();
        let mut ok_any = false;

        if let Ok((ts, ars, als)) = ym_primary {
            ok_any = true;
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
        if let Some((ts, ars, als)) = ym_alias {
            ok_any = true;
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

        // Fallback to Deezer only if Yandex Music returned nothing at all
        if !ok_any || (track_map.is_empty() && artist_map.is_empty() && album_map.is_empty()) {
            let mut terms = search_terms(q);
            terms.truncate(2);
            let futs: Vec<_> = terms.iter().map(|t| self.search_exact(t, kind)).collect();
            for res in futures_util::future::join_all(futs).await {
                if let Ok((ts, ars, als)) = res {
                    ok_any = true;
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
            }
        }

        // Merge non-duplicate official Western releases from iTunes (e.g. Travis Scott UTOPIA)
        let existing_track_sigs: HashSet<String> = track_map
            .values()
            .map(|t| format!("{}|{}", artist_key(&t.artist), norm_text(&t.title)))
            .collect();
        for t in it_tracks {
            ok_any = true;
            let sig = format!("{}|{}", artist_key(&t.artist), norm_text(&t.title));
            if !existing_track_sigs.contains(&sig) {
                track_map.entry(t.id.clone()).or_insert(t);
            }
        }
        let existing_album_sigs: HashSet<String> = album_map
            .values()
            .map(|a| format!("{}|{}", artist_key(&a.artist), norm_text(&a.title)))
            .collect();
        for al in it_albums {
            ok_any = true;
            let sig = format!("{}|{}", artist_key(&al.artist), norm_text(&al.title));
            if !existing_album_sigs.contains(&sig) {
                album_map.entry(al.id).or_insert(al);
            }
        }

        if !ok_any {
            return Err(anyhow!("Search failed across all catalog providers"));
        }

        let forms = build_query_forms(q);
        let query_lower = q.to_lowercase();
        let query_is_ru = has_cyrillic(q) || !resolve_alias(q).is_empty();

        let mut artists: Vec<CatalogArtist> = artist_map.into_values().collect();
        artists.sort_by(|a, b| {
            Self::score_artist(b, &forms, query_is_ru)
                .total_cmp(&Self::score_artist(a, &forms, query_is_ru))
        });
        // artist_map already deduplicates by provider ID. Keep namesakes visible
        // and only boost an unambiguous exact match, before truncating results.
        let matched_artist_id = {
            let mut matches = artists.iter().filter(|a| {
                forms.iter().any(|f| !f.key.is_empty() && artist_key(&a.name) == f.key)
            });
            match (matches.next(), matches.next()) {
                (Some(artist), None) => artist.id,
                _ => 0,
            }
        };
        artists.truncate(14);

        let mut tracks: Vec<Track> = track_map.into_values().collect();
        tracks.sort_by(|a, b| {
            let sa = self.score_track(a, &forms, &query_lower, query_is_ru, matched_artist_id)
                + if a.source == "yandex" { 6.0 } else { 0.0 }
                + if a.contributors.len() > 1 { 2.0 } else { 0.0 }
                + self
                    .track_meta
                    .get(&a.id)
                    .map(|m| if m.available { 4.0 } else { -20.0 })
                    .unwrap_or(0.0);
            let sb = self.score_track(b, &forms, &query_lower, query_is_ru, matched_artist_id)
                + if b.source == "yandex" { 6.0 } else { 0.0 }
                + if b.contributors.len() > 1 { 2.0 } else { 0.0 }
                + self
                    .track_meta
                    .get(&b.id)
                    .map(|m| if m.available { 4.0 } else { -20.0 })
                    .unwrap_or(0.0);
            sb.total_cmp(&sa)
        });
        let tracks: Vec<Track> = deduplicate_tracks_smart(tracks).into_iter().take(40).collect();

        let mut albums: Vec<CatalogAlbum> = album_map.into_values().collect();
        albums.sort_by(|a, b| {
            let sa = Self::score_album(a, &forms, query_is_ru, matched_artist_id)
                + if decode_ym_id(a.id).is_some() { 5.0 } else { 0.0 };
            let sb = Self::score_album(b, &forms, query_is_ru, matched_artist_id)
                + if decode_ym_id(b.id).is_some() { 5.0 } else { 0.0 };
            sb.total_cmp(&sa)
        });
        // Deduplicate albums by artist_key + norm title
        let mut seen_al_sig = HashSet::new();
        albums.retain(|al| {
            let sig = (al.artist_id, norm_text(&al.title));
            al.artist_id <= 0 || sig.1.is_empty() || seen_al_sig.insert(sig)
        });
        albums.truncate(20);

        Ok((tracks, artists, albums))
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

    // Continue the original query after the ranked first page (Yandex Music primary, Deezer fallback).
    pub async fn search_track_page(&self, query: &str, index: usize) -> Result<Value> {
        let q_raw = query.trim();
        let alias = resolve_alias(q_raw);
        let q = if !alias.is_empty() { alias.as_str() } else { q_raw };
        let encoded = urlencoding::encode(q);
        let page = index / 20;
        if let Ok(result) = self
            .fetch_yandex(format!("/search?type=track&text={encoded}&page={page}"))
            .await
        {
            if let Some(rows) = result
                .pointer("/result/tracks/results")
                .and_then(|v| v.as_array())
            {
                let tracks: Vec<Track> = rows
                    .iter()
                    .filter(|r| {
                        r.get("type").and_then(|t| t.as_str()).unwrap_or("music") == "music"
                    })
                    .map(|r| self.normalize_yandex_track(r))
                    .collect();
                let total = result
                    .pointer("/result/tracks/total")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let next = (page + 1) * 20;
                let more = !rows.is_empty() && (total > next as u64 || rows.len() >= 20);
                return Ok(json!({ "tracks": tracks, "nextIndex": more.then_some(next) }));
            }
        }
        let result = self
            .fetch_deezer(format!("/search/track?q={encoded}&limit=25&index={index}"))
            .await?;
        let rows = result["data"].as_array().ok_or_else(|| anyhow::anyhow!("Нет данных поиска"))?;
        let tracks: Vec<_> = rows.iter().map(|r| self.normalize_deezer_track(r)).collect();
        let next = index + rows.len();
        let more = !rows.is_empty() && (result["next"].as_str().is_some()
            || result["total"].as_u64().is_some_and(|total| total > next as u64));
        Ok(json!({ "tracks": tracks, "nextIndex": more.then_some(next) }))
    }

    pub async fn search_catalog(&self, query: &str, kind: &str) -> Result<Value> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(json!({
                "query": "",
                "topResult": null,
                "tracks": [],
                "artists": [],
                "albums": []
            }));
        }
        let (tracks, artists, albums) = self.search_variants(q, kind).await?;
        let alt = alternate_layout(q);
        if !alt.is_empty() && !Self::contains_query(&tracks, &artists, &albums, q) {
            if let Ok((ct, ca, cal)) = self.search_variants(&alt, kind).await {
                if Self::contains_query(&ct, &ca, &cal, &alt) {
                    let top = Self::pick_top_result(&alt, &ct, &ca, &cal);
                    return Ok(json!({
                        "query": q,
                        "correctedQuery": alt,
                        "topResult": top,
                        "tracks": ct,
                        "artists": ca,
                        "albums": cal,
                    }));
                }
            }
        }
        let top = Self::pick_top_result(q, &tracks, &artists, &albums);
        Ok(json!({
            "query": q,
            "topResult": top,
            "tracks": tracks,
            "artists": artists,
            "albums": albums,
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
        }
        let album_futs: Vec<_> = profile
            .seed_album_ids
            .iter()
            .take(4)
            .map(|&aid| self.fetch_deezer(format!("/album/{aid}")))
            .collect();
        for res in futures_util::future::join_all(album_futs).await {
            if let Ok(raw) = res {
                if let Some(gid) = raw
                    .get("genre_id")
                    .and_then(|v| v.as_i64())
                    .and_then(map_deezer_genre)
                {
                    *weights.entry(gid).or_insert(0) += 3;
                }
                if let Some(arr) = raw.pointer("/genres/data").and_then(|v| v.as_array()) {
                    for g in arr {
                        if let Some(gid) = g
                            .get("id")
                            .and_then(|v| v.as_i64())
                            .and_then(map_deezer_genre)
                        {
                            *weights.entry(gid).or_insert(0) += 2;
                        }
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
                let futs: Vec<_> = bp
                    .artist_ids
                    .iter()
                    .map(|&aid| async move {
                        let list = self.fetch_artist_top_tracks(aid, 10).await;
                        (
                            aid,
                            list.iter()
                                .map(|r| self.normalize_deezer_track(r))
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect();
                let pool: HashMap<i64, Vec<Track>> =
                    futures_util::future::join_all(futs).await.into_iter().collect();
                if let Some((pl, tracks)) = self.build_curated_from_pool(
                    bp.id,
                    bp.title,
                    bp.description,
                    bp.creator,
                    bp.artist_ids,
                    None,
                    &pool,
                ) {
                    return Ok(json!({ "playlist": pl, "tracks": tracks }));
                }
            }
            if let Some(rest) = raw_id.strip_prefix("ru:artist-wave:") {
                if let Ok(aid) = rest.parse::<i64>() {
                    if aid > 0 {
                        let (art, rel) = tokio::join!(
                            self.fetch_deezer(format!("/artist/{aid}")),
                            self.fetch_deezer(format!("/artist/{aid}/related?limit=6"))
                        );
                        let name = art
                            .ok()
                            .and_then(|v| v.get("name").and_then(|s| s.as_str()).map(|s| s.to_string()))
                            .unwrap_or_else(|| "артиста".into());
                        let mut ids = vec![aid];
                        if let Ok(rv) = rel {
                            if let Some(arr) = rv.get("data").and_then(|v| v.as_array()) {
                                for a in arr {
                                    if let Some(rid) = a.get("id").and_then(|v| v.as_i64()) {
                                        if rid > 0 {
                                            ids.push(rid);
                                        }
                                    }
                                }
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
                                        .map(|r| self.normalize_deezer_track(r))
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
            .map(|&id| self.fetch_deezer(format!("/artist/{id}/related?limit=6")))
            .collect();
        let mut seen: HashSet<i64> = ids.iter().copied().collect();
        let mut related = Vec::new();
        for res in futures_util::future::join_all(rel_futs).await {
            if let Ok(val) = res {
                if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                    for raw in arr {
                        let a = Self::normalize_deezer_artist(raw);
                        if a.id > 0 && seen.insert(a.id) {
                            related.push(a);
                        }
                    }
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
                let mut t = self.normalize_deezer_track(&item);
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

        let mood_genres: &[i64] = match mood {
            "chill" => &[129, 98, 165, 85],
            "energy" => &[106, 113, 116, 152],
            _ => &[],
        };

        let mut pool_ids: Vec<i64> = Vec::new();
        if mood == "familiar" && !seed_artists.is_empty() {
            pool_ids.extend(seed_artists.iter().take(8).map(|a| a.id));
        } else if mood == "discovery" && !seed_artists.is_empty() {
            let futs: Vec<_> = seed_artists
                .iter()
                .take(3)
                .map(|sa| self.fetch_deezer(format!("/artist/{}/related?limit=6", sa.id)))
                .collect();
            let seed_set: HashSet<i64> = seed_artists.iter().map(|a| a.id).collect();
            for res in futures_util::future::join_all(futs).await {
                if let Ok(val) = res {
                    if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                        for raw in arr {
                            let aid = raw.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                            if aid > 0 && !seed_set.contains(&aid) && !disliked_artists.contains(&aid) {
                                pool_ids.push(aid);
                            }
                        }
                    }
                }
            }
        } else if !mood_genres.is_empty() {
            for &gid in mood_genres {
                if let Some(&(_, list)) = RU_GENRE_ARTISTS.iter().find(|(id, _)| *id == gid) {
                    for &(aid, _) in list.iter().take(4) {
                        if !disliked_artists.contains(&aid) {
                            pool_ids.push(aid);
                        }
                    }
                }
            }
        } else {
            let futs: Vec<_> = seed_artists
                .iter()
                .take(2)
                .map(|sa| self.fetch_deezer(format!("/artist/{}/related?limit=6", sa.id)))
                .collect();
            let mut rel_ids = Vec::new();
            for res in futures_util::future::join_all(futs).await {
                if let Ok(val) = res {
                    if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                        for raw in arr {
                            let aid = raw.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                            if aid > 0 && !disliked_artists.contains(&aid) {
                                rel_ids.push(aid);
                            }
                        }
                    }
                }
            }
            pool_ids.extend(seed_artists.iter().take(4).map(|a| a.id));
            pool_ids.extend(rel_ids.into_iter().take(5));
            for &(gid, take_n) in &[(116, 3usize), (132, 3), (152, 2), (85, 2)] {
                if let Some(&(_, list)) = RU_GENRE_ARTISTS.iter().find(|(id, _)| *id == gid) {
                    for &(aid, _) in list.iter().take(take_n) {
                        if !disliked_artists.contains(&aid) {
                            pool_ids.push(aid);
                        }
                    }
                }
            }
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
                    .map(|r| self.normalize_deezer_track(r))
                    .filter(|t| {
                        !t.id.is_empty()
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

    async fn get_yandex_artist_data(&self, ym_id: i64) -> Result<Value> {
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
        let normalized = self.normalize_yandex_artist(artist_raw);
        if decode_ym_id(normalized.id) != Some(ym_id) {
            return Err(anyhow!("Yandex artist ID mismatch"));
        }
        let mut artist = json!(normalized);
        if let Some(count) = brief.pointer("/result/stats/lastMonthListeners")
            .and_then(Value::as_u64).filter(|n| *n > 0) {
            artist["monthly_listeners"] = json!(count);
        }

        let mut combined_tracks: Vec<Track> = Vec::new();
        if let Some(arr) = brief
            .pointer("/result/popularTracks")
            .and_then(|v| v.as_array())
        {
            for r in arr {
                combined_tracks.push(self.normalize_yandex_track(r));
            }
        }
        if let Ok(tv) = tracks_res {
            if let Some(arr) = tv.pointer("/result/tracks").and_then(|v| v.as_array()) {
                for r in arr {
                    combined_tracks.push(self.normalize_yandex_track(r));
                }
            }
        }
        let tracks = deduplicate_tracks_smart(combined_tracks);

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

        // Keep external releases separate until a cross-service identity is confirmed.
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

        Ok(json!({
            "artist": artist,
            "topTracks": tracks,
            "albums": albums,
            "related": related
        }))
    }

    pub async fn get_artist(&self, artist_id: &str) -> Result<Value> {
        let id: i64 = artist_id
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| anyhow!("Invalid artist id"))?;

        if let Some(ym_id) = decode_ym_id(id) {
            return self.get_yandex_artist_data(ym_id).await;
        }

        if let Some(it_id) = decode_itunes_id(id) {
            let val = self
                .fetch_itunes(format!("/lookup?id={it_id}&entity=album,song&limit=100"))
                .await?;
            let results = val
                .get("results")
                .and_then(|v| v.as_array())
                .ok_or_else(|| anyhow!("iTunes artist not found"))?;
            let mut artist = CatalogArtist {
                id,
                name: String::new(),
                picture_url: String::new(),
                nb_fan: 0,
                nb_album: 0,
                link: String::new(),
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
            return Ok(json!({
                "artist": artist,
                "topTracks": deduplicate_tracks_smart(tracks),
                "albums": albums,
                "related": []
            }));
        }

        // Legacy Deezer artist ID -> fetch Deezer profile AND cross-lookup Yandex Music by exact name!
        let artist_raw = self.fetch_deezer(&format!("/artist/{id}")).await?;
        let mut artist = Self::normalize_deezer_artist(&artist_raw);
        if !artist.name.is_empty() {
            if let Some((ym_id, _, _)) = self.resolve_ym_artist_id(&artist.name).await {
                if let Ok(mut ym_data) = self.get_yandex_artist_data(ym_id).await {
                    // Keep the legacy ID on the artist header so followed_artists toggle matches
                    if let Some(obj) = ym_data.get_mut("artist").and_then(|v| v.as_object_mut()) {
                        obj.insert("id".into(), json!(artist.id));
                        if artist.picture_url.is_empty() {
                            if let Some(pic) = obj.get("picture_url").and_then(|v| v.as_str()) {
                                artist.picture_url = pic.to_string();
                            }
                        } else {
                            obj.insert("picture_url".into(), json!(artist.picture_url));
                        }
                    }
                    return Ok(ym_data);
                }
            }
        }

        let (top_raw, albums_raw, related_raw, search_raw) = tokio::join!(
            self.fetch_deezer(format!("/artist/{id}/top?limit=25")),
            self.fetch_deezer(format!("/artist/{id}/albums?limit=100")),
            self.fetch_deezer(format!("/artist/{id}/related?limit=10")),
            self.fetch_deezer(format!(
                "/search/track?q={}&limit=100",
                urlencoding::encode(&artist.name)
            ))
        );

        let top_tracks: Vec<Track> = top_raw
            .ok()
            .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
            .map(|a| {
                a.iter()
                    .map(|r| {
                        let mut t = self.normalize_deezer_track(r);
                        if t.artist.is_empty() {
                            t.artist = artist.name.clone();
                            t.artist_id = artist.id;
                        }
                        t
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut albums: Vec<CatalogAlbum> = albums_raw
            .ok()
            .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
            .map(|a| {
                a.iter()
                    .map(|r| {
                        let mut al = Self::normalize_deezer_album(r);
                        if al.artist.is_empty() {
                            al.artist = artist.name.clone();
                            al.artist_id = artist.id;
                        }
                        al
                    })
                    .collect()
            })
            .unwrap_or_default();
        albums.sort_by(|a, b| b.release_date.cmp(&a.release_date));

        let related: Vec<CatalogArtist> = related_raw
            .ok()
            .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
            .map(|a| a.iter().map(Self::normalize_deezer_artist).collect())
            .unwrap_or_default();

        let found: Vec<Track> = search_raw
            .ok()
            .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
            .map(|a| a.iter().map(|r| self.normalize_deezer_track(r)).collect())
            .unwrap_or_default();

        let belongs =
            |t: &Track| t.artist_id == id || t.contributors.iter().any(|c| c.id == id);
        let mut extra: Vec<Track> = found.into_iter().filter(|t| belongs(t)).collect();
        extra.sort_by(|a, b| self.get_track_rank(b).cmp(&self.get_track_rank(a)));

        let mut combined = top_tracks;
        combined.extend(extra);
        let tracks = unique_recordings(combined);

        Ok(json!({
            "artist": artist,
            "topTracks": tracks,
            "albums": albums,
            "related": related
        }))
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

        let raw = self.fetch_deezer(&format!("/album/{id}")).await?;
        let album = Self::normalize_deezer_album(&raw);
        let mut tracks: Vec<Track> = raw
            .pointer("/tracks/data")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .enumerate()
                    .map(|(idx, item)| {
                        let mut t = self.normalize_deezer_track(item);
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
                        if t.disc_number.is_none() {
                            t.disc_number = Some(1);
                        }
                        if t.track_position.is_none() {
                            t.track_position = Some((idx + 1) as i64);
                        }
                        t
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Follow pagination on large Deezer albums/compilations
        if raw.pointer("/tracks/next").and_then(|v| v.as_str()).is_some() {
            let mut idx = tracks.len();
            while idx < 500 {
                let Ok(page) = self
                    .fetch_deezer(format!("/album/{id}/tracks?limit=100&index={idx}"))
                    .await
                else {
                    break;
                };
                let Some(arr) = page.get("data").and_then(|v| v.as_array()) else {
                    break;
                };
                if arr.is_empty() {
                    break;
                }
                for item in arr {
                    let mut t = self.normalize_deezer_track(item);
                    t.album_id = album.id;
                    t.album = album.title.clone();
                    if t.cover_url.is_empty() {
                        t.cover_url = album.cover_url.clone();
                    }
                    t.track_position.get_or_insert((tracks.len() + 1) as i64);
                    tracks.push(t);
                }
                idx += arr.len();
                if page.get("next").and_then(|v| v.as_str()).is_none() {
                    break;
                }
            }
        }
        Ok(json!({ "album": album, "tracks": tracks }))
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
