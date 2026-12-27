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

const DEEZER_API_BASE: &str = "https://api.deezer.com";
const CACHE_TTL_MS: i64 = 5 * 60 * 1000;
const CACHE_MAX_ENTRIES: usize = 350;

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
            (4050205, "The Weeknd"),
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
        let sig = format!("{}|{}", artist_key(&t.artist), norm_text(&t.title));
        if sig.len() > 2 && seen_sig.contains(&sig) {
            continue;
        }
        seen_id.insert(t.id.clone());
        if let Some(k) = isrc_key {
            seen_id.insert(k);
        }
        if sig.len() > 2 {
            seen_sig.insert(sig);
        }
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
            link: format!("https://www.deezer.com/album/{}", t.album_id),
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
    cache: Mutex<HashMap<String, (Value, i64)>>,
    track_ranks: DashMap<String, i64>,
    curated_cache: Mutex<HashMap<String, (CatalogPlaylist, Vec<Track>, i64)>>,
    recent_wave_served: Mutex<Vec<(String, i64)>>,
}

impl CatalogService {
    pub fn new(client: Client) -> Arc<Self> {
        Arc::new(Self {
            client,
            semaphore: Arc::new(Semaphore::new(6)),
            cache: Mutex::new(HashMap::new()),
            track_ranks: DashMap::new(),
            curated_cache: Mutex::new(HashMap::new()),
            recent_wave_served: Mutex::new(Vec::new()),
        })
    }

    pub fn http_client(&self) -> &Client {
        &self.client
    }

    pub fn is_known_ru_artist(&self, artist_id: i64) -> bool {
        RU_INDEX.1.contains(&artist_id)
    }

    pub fn normalize_deezer_artist_pub(raw: &Value) -> CatalogArtist {
        Self::normalize_deezer_artist(raw)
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
        let url = format!("{DEEZER_API_BASE}{ep}");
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
        candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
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

    async fn search_variants(
        &self,
        query: &str,
        kind: &str,
    ) -> Result<(Vec<Track>, Vec<CatalogArtist>, Vec<CatalogAlbum>)> {
        let q = query.trim();
        if q.is_empty() {
            return Ok((vec![], vec![], vec![]));
        }
        let mut terms = search_terms(q);
        for sep in [" - ", " — ", " – "] {
            if let Some((a, b)) = q.split_once(sep) {
                if terms.len() < 4 {
                    let joined = format!("{} {}", a.trim(), b.trim());
                    if !terms.contains(&joined) {
                        terms.push(joined);
                    }
                }
                break;
            }
        }

        let futs: Vec<_> = terms.iter().map(|t| self.search_exact(t, kind)).collect();
        let results = futures_util::future::join_all(futs).await;
        let mut track_map: HashMap<String, Track> = HashMap::new();
        let mut artist_map: HashMap<i64, CatalogArtist> = HashMap::new();
        let mut album_map: HashMap<i64, CatalogAlbum> = HashMap::new();
        let mut ok_any = false;
        let mut first_err = None;

        for res in results {
            match res {
                Ok((ts, ars, als)) => {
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
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }
        if !ok_any {
            return Err(first_err.unwrap_or_else(|| anyhow!("Search failed")));
        }

        let forms = build_query_forms(q);
        let query_lower = q.to_lowercase();
        let query_is_ru = has_cyrillic(q) || !resolve_alias(q).is_empty();

        let mut artists: Vec<CatalogArtist> = artist_map.into_values().collect();
        artists.sort_by(|a, b| {
            Self::score_artist(b, &forms, query_is_ru)
                .partial_cmp(&Self::score_artist(a, &forms, query_is_ru))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        artists.truncate(14);

        let matched_artist_id = artists
            .iter()
            .find(|a| forms.iter().any(|f| !f.key.is_empty() && artist_key(&a.name) == f.key))
            .map(|a| a.id)
            .unwrap_or(0);

        let mut tracks: Vec<Track> = track_map.into_values().collect();
        tracks.sort_by(|a, b| {
            self.score_track(b, &forms, &query_lower, query_is_ru, matched_artist_id)
                .partial_cmp(&self.score_track(
                    a,
                    &forms,
                    &query_lower,
                    query_is_ru,
                    matched_artist_id,
                ))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let tracks: Vec<Track> = deduplicate_tracks_smart(tracks).into_iter().take(40).collect();

        let mut albums: Vec<CatalogAlbum> = album_map.into_values().collect();
        albums.sort_by(|a, b| {
            Self::score_album(b, &forms, query_is_ru, matched_artist_id)
                .partial_cmp(&Self::score_album(a, &forms, query_is_ru, matched_artist_id))
                .unwrap_or(std::cmp::Ordering::Equal)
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

    // Continue the original query after the ranked, multi-variant first page.
    pub async fn search_track_page(&self, query: &str, index: usize) -> Result<Value> {
        let encoded = urlencoding::encode(query.trim());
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

    pub async fn get_charts(&self, profile: &UserProfile) -> Result<Value> {
        let ru_top_ids = [
            14277587i64, 5603958, 12250622, 11028668, 4505880, 4170146, 8720732, 73922432,
        ];
        let mut artist_ids = Vec::new();
        for sa in profile.seed_artists.iter().take(3) {
            if !artist_ids.contains(&sa.id) {
                artist_ids.push(sa.id);
            }
        }
        for id in ru_top_ids {
            if !artist_ids.contains(&id) && artist_ids.len() < 8 {
                artist_ids.push(id);
            }
        }

        let top_futs: Vec<_> = artist_ids
            .iter()
            .map(|&id| self.fetch_artist_top_tracks(id, 4))
            .collect();
        let art_futs: Vec<_> = artist_ids
            .iter()
            .map(|&id| self.fetch_deezer(format!("/artist/{id}")))
            .collect();
        let (top_lists, art_results) = tokio::join!(
            futures_util::future::join_all(top_futs),
            futures_util::future::join_all(art_futs)
        );

        let ru_tracks = interleave_by_artist(
            top_lists
                .into_iter()
                .map(|l| l.iter().map(|r| self.normalize_deezer_track(r)).collect())
                .collect(),
            20,
        );
        let ru_artists: Vec<CatalogArtist> = art_results
            .into_iter()
            .filter_map(|r| r.ok())
            .filter(|v| v.get("id").is_some() && v.get("name").is_some())
            .map(|v| Self::normalize_deezer_artist(&v))
            .collect();

        if ru_tracks.len() >= 4 {
            let albums = extract_albums_from_tracks(&ru_tracks);
            return Ok(json!({
                "tracks": ru_tracks,
                "albums": albums,
                "artists": ru_artists,
                "playlists": []
            }));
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
            .map(|sa| self.fetch_deezer(format!("/artist/{}/related?limit=10", sa.id)))
            .collect();
        let rel_results = futures_util::future::join_all(rel_futs).await;
        let seed_set_all: HashSet<i64> = profile.seed_artists.iter().map(|a| a.id).collect();
        let mut rel_overlap: HashMap<i64, (CatalogArtist, usize)> = HashMap::new();
        let mut first_rel_ids = Vec::new();
        for (idx, res) in rel_results.into_iter().enumerate() {
            if let Ok(val) = res {
                if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                    for raw in arr {
                        let a = Self::normalize_deezer_artist(raw);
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
                    .map(|r| self.normalize_deezer_track(r))
                    .collect();
                (id, tracks)
            })),
            futures_util::future::join_all(album_artist_ids.iter().take(4).map(|&id| async move {
                let res = self
                    .fetch_deezer(&format!("/artist/{id}/albums?limit=6"))
                    .await
                    .ok();
                (id, res)
            })),
            futures_util::future::join_all(
                missing_artist_ids
                    .iter()
                    .map(|&id| self.fetch_deezer(format!("/artist/{id}")))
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
        for (id, list) in top_entries {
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
        for res in artist_details {
            if let Ok(raw) = res {
                let a = Self::normalize_deezer_artist(&raw);
                if a.id > 0 && !a.name.is_empty() {
                    artist_names.insert(a.id, a.name.clone());
                    fetched_artists.push(a);
                }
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
        for bp in &blueprints {
            let ex = if bp.exclude_liked {
                Some(&liked_ids)
            } else {
                None
            };
            if let Some((pl, _)) = self.build_curated_from_pool(
                &bp.id,
                &bp.title,
                &bp.description,
                &bp.creator,
                &bp.artist_ids,
                ex,
                &top_pool,
            ) {
                ru_playlists.push(pl);
            }
        }

        let mut seen_alb = HashSet::new();
        let mut ru_albums = Vec::new();
        for (aid, maybe_res) in album_lists {
            let Some(val) = maybe_res else { continue };
            let artist_name = artist_names.get(&aid).cloned().unwrap_or_default();
            let mut items: Vec<CatalogAlbum> = val
                .get("data")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|raw| {
                            let mut alb = Self::normalize_deezer_album(raw);
                            if alb.artist.is_empty() {
                                alb.artist = artist_name.clone();
                                alb.artist_id = aid;
                            }
                            alb
                        })
                        .filter(|a| a.id > 0 && !a.title.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            items.sort_by(|a, b| b.release_date.cmp(&a.release_date));
            let mut taken = 0;
            for alb in items {
                if seen_alb.insert(alb.id) {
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

    pub async fn get_artist(&self, artist_id: &str) -> Result<Value> {
        let id: i64 = artist_id
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| anyhow!("Invalid artist id"))?;
        let artist_raw = self.fetch_deezer(&format!("/artist/{id}")).await?;
        let artist = Self::normalize_deezer_artist(&artist_raw);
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
        let raw = self.fetch_deezer(&format!("/album/{id}")).await?;
        let album = Self::normalize_deezer_album(&raw);
        let tracks: Vec<Track> = raw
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
        Ok(json!({ "album": album, "tracks": tracks }))
    }

    pub async fn get_track(&self, deezer_id: &str) -> Result<Track> {
        let clean = deezer_id.strip_prefix("dz:").unwrap_or(deezer_id);
        let num: i64 = clean
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| anyhow!("Invalid track id"))?;
        let raw = self.fetch_deezer(&format!("/track/{num}")).await?;
        Ok(self.normalize_deezer_track(&raw))
    }
}
