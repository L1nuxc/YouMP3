use crate::db::MusicDb;
use crate::models::{GraphNeighbor, SeedArtist, Track, TrackFeatures, UserProfile};
use crate::services::catalog::{CatalogArtist, CatalogService};
use crate::utils::artist_search::{artist_key, fold_yo};
use crate::utils::now_ms;
use anyhow::Result;
use rand::seq::SliceRandom;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

const GRAPH_CACHE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000; // 7 days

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
    "instrumental version",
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveParams {
    pub character: String, // "familiar" | "balance" | "discovery"
    pub mood: String,      // "any" | "calm" | "energetic" | "focus"
    pub language: String,  // "any" | "ru" | "foreign"
    pub exclude_ids: Vec<String>,
    pub session_id: String,
    pub session_liked_artists: Vec<i64>,
    pub session_skipped_artists: Vec<i64>,
    pub seed_artist_id: Option<i64>,
    pub lastfm_api_key: Option<String>,
}

impl WaveParams {
    pub fn from_query(params: &HashMap<String, String>, env_lastfm: Option<String>) -> Self {
        let raw_mood = params.get("mood").map(|s| s.as_str()).unwrap_or("");
        let raw_char = params.get("character").map(|s| s.as_str()).unwrap_or("");
        let raw_lang = params.get("language").map(|s| s.as_str()).unwrap_or("any");

        // Backward-compatible mapping for legacy mood presets (mix/discovery/familiar/chill/energy)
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
            "any" | "mix" | "familiar" | "discovery" | "" => "any".to_string(),
            _ => "any".to_string(),
        };

        let language = match raw_lang {
            "ru" | "foreign" | "any" => raw_lang.to_string(),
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

        let session_id = params
            .get("session")
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("w{}", now_ms()));

        Self {
            character,
            mood,
            language,
            exclude_ids: parse_str_list("exclude"),
            session_id,
            session_liked_artists: parse_id_list("session_liked"),
            session_skipped_artists: parse_id_list("session_skipped"),
            seed_artist_id,
            lastfm_api_key: env_lastfm,
        }
    }
}

#[derive(Debug, Clone)]
struct Candidate {
    track: Track,
    base_score: f64,
    source_kind: &'static str, // "radio" | "related_1hop" | "related_2hop" | "deep_cut" | "forgotten" | "lastfm" | "cold_start"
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

fn is_noise_track(title: &str) -> bool {
    let lower = title.to_lowercase();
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

/// Weighted sampling without replacement so every launch explores a fresh mix of the user's taste.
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
                // Deezer replaygain: more negative gain = louder/more compressed;
                // Wait: Deezer `gain` is ReplayGain adjustment in dB:
                // e.g. -12.8 dB on loud/dynamic tracks or -6 dB. Wait: let's handle both ends softly!
                // Actually in ReplayGain, `-12 dB` means the track is LOUDER (needs -12 dB attenuation)
                // while `-5 dB` or `-2 dB` or `+1 dB` means the track is QUIETER/softer!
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
                // More negative ReplayGain = louder, punchier mastering
                if gain <= -9.5 {
                    s += 1.2;
                } else if gain >= -5.5 {
                    s -= 1.1;
                }
            }
            if has_tag(ENERGETIC_TAGS) {
                s += 2.2;
            }
            if has_tag(CALM_TAGS) {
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
        _ => 0.0,
    }
}

fn score_language(track: &Track, language: &str, catalog: &CatalogService) -> f64 {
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
        _ => 0.0,
    }
}

/// Optional Last.fm API similarity + tags lookup (public API key only, zero user login).
async fn fetch_lastfm_similar_artists(
    catalog: &CatalogService,
    api_key: &str,
    artist_name: &str,
) -> Vec<(String, f64)> {
    if api_key.trim().is_empty() || artist_name.trim().is_empty() {
        return vec![];
    }
    let url = format!(
        "https://ws.audioscrobbler.com/2.0/?method=artist.getSimilar&artist={}&api_key={}&format=json&limit=12&autocorrect=1",
        urlencoding::encode(artist_name.trim()),
        urlencoding::encode(api_key.trim()),
    );
    let Ok(resp) = catalog
        .http_client()
        .get(&url)
        .header("User-Agent", "YouMP3/1.0.3")
        .timeout(Duration::from_millis(2400))
        .send()
        .await
    else {
        return vec![];
    };
    if !resp.status().is_success() {
        return vec![];
    }
    let Ok(val) = resp.json::<Value>().await else {
        return vec![];
    };
    val.pointer("/similarartists/artist")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let name = item.get("name")?.as_str()?.trim().to_string();
                    if name.is_empty() {
                        return None;
                    }
                    let match_score = item
                        .get("match")
                        .and_then(|m| {
                            m.as_f64()
                                .or_else(|| m.as_str().and_then(|s| s.parse::<f64>().ok()))
                        })
                        .unwrap_or(0.5);
                    Some((name, match_score))
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn fetch_lastfm_track_tags(
    catalog: &CatalogService,
    api_key: &str,
    artist_name: &str,
    track_title: &str,
) -> Vec<String> {
    if api_key.trim().is_empty() || artist_name.trim().is_empty() || track_title.trim().is_empty() {
        return vec![];
    }
    let url = format!(
        "https://ws.audioscrobbler.com/2.0/?method=track.getTopTags&artist={}&track={}&api_key={}&format=json&autocorrect=1",
        urlencoding::encode(artist_name.trim()),
        urlencoding::encode(track_title.trim()),
        urlencoding::encode(api_key.trim()),
    );
    let Ok(resp) = catalog
        .http_client()
        .get(&url)
        .header("User-Agent", "YouMP3/1.0.3")
        .timeout(Duration::from_millis(2000))
        .send()
        .await
    else {
        return vec![];
    };
    if !resp.status().is_success() {
        return vec![];
    }
    let Ok(val) = resp.json::<Value>().await else {
        return vec![];
    };
    val.pointer("/toptags/tag")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .take(8)
                .filter_map(|t| t.get("name")?.as_str().map(|s| s.trim().to_lowercase()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Fetch related artists for a given artist_id, using 7-day SQLite cache first.
async fn get_artist_neighbors(
    catalog: &CatalogService,
    db: &MusicDb,
    artist_id: i64,
    artist_name: &str,
    lastfm_key: Option<&str>,
) -> Vec<GraphNeighbor> {
    let cached = db.get_cached_graph_neighbors(artist_id, GRAPH_CACHE_TTL_MS);
    if cached.len() >= 6 {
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
                    let w = 1.0 - (idx as f64) * 0.035;
                    neighbors.push(GraphNeighbor {
                        artist_id: a.id,
                        name: a.name,
                        picture_url: a.picture_url,
                        weight: w.max(0.35),
                    });
                }
            }
        }
    }
    if !neighbors.is_empty() {
        db.save_graph_neighbors(artist_id, "deezer", &neighbors);
    }

    // Optional Last.fm artist similarity enrichment (resolves top 4 similar names to Deezer artist IDs)
    if let Some(key) = lastfm_key.filter(|k| !k.trim().is_empty()) {
        if !artist_name.is_empty() {
            let lfm = fetch_lastfm_similar_artists(catalog, key, artist_name).await;
            let mut lfm_neighbors = Vec::new();
            for (sim_name, sim_score) in lfm.into_iter().take(4) {
                if let Ok(res) = catalog
                    .fetch_deezer(format!(
                        "/search/artist?q={}&limit=2",
                        urlencoding::encode(&sim_name)
                    ))
                    .await
                {
                    if let Some(first) = res.pointer("/data/0") {
                        let a = CatalogService::normalize_deezer_artist_pub(first);
                        if a.id > 0
                            && a.id != artist_id
                            && artist_key(&a.name) == artist_key(&sim_name)
                            && seen.insert(a.id)
                        {
                            let gn = GraphNeighbor {
                                artist_id: a.id,
                                name: a.name,
                                picture_url: a.picture_url,
                                weight: (0.7 + sim_score * 0.8).clamp(0.5, 1.5),
                            };
                            lfm_neighbors.push(gn.clone());
                            neighbors.push(gn);
                        }
                    }
                }
            }
            if !lfm_neighbors.is_empty() {
                db.save_graph_neighbors(artist_id, "lastfm", &lfm_neighbors);
            }
        }
    }

    neighbors
}

/// Select a diverse, non-repeating wave queue using stochastic Gumbel-top-k with strict artist spacing.
fn select_diverse_wave(
    candidates: Vec<Candidate>,
    target_len: usize,
    character: &str,
    mood: &str,
    language: &str,
    features_map: &HashMap<String, TrackFeatures>,
    recent_artist_counts: &HashMap<i64, i64>,
    session_liked_artists: &HashSet<i64>,
    session_skipped_artists: &HashSet<i64>,
    catalog: &CatalogService,
) -> Vec<(Track, String)> {
    let mut rng = rand::thread_rng();

    // Pre-score every candidate + add Gumbel temperature noise so every launch is fresh & unique.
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
            let l_score = score_language(&cand.track, language, catalog);

            // Character alignment bonus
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
                    // Balanced mix: gently favor unheard tracks while keeping familiar touchpoints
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

            // Gumbel(0, 1) noise: -ln(-ln(u))
            let u: f64 = rng.gen_range(0.001..0.999);
            let gumbel = -(-u.ln()).ln() * temp;

            let total = cand.base_score + m_score + l_score + c_score + fatigue_pen + session_adj + gumbel;
            Scored { cand, score: total }
        })
        .collect();

    scored.sort_by(|a, b| b.score.total_cmp(&a.score));

    // Greedy diversity pass: enforce max 2 tracks/artist and min gap of 5 positions between same artist.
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
                // In strict language mode, don't let badly mismatched language slip into strict pass
                if strict_pass && language != "any" {
                    let is_ru = is_russian_track(&item.cand.track, catalog);
                    if (language == "ru" && !is_ru) || (language == "foreign" && is_ru) {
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
    let disliked_tracks: HashSet<&str> =
        profile.disliked_track_ids.iter().map(|s| s.as_str()).collect();
    let disliked_artists: HashSet<i64> = profile.disliked_artist_ids.iter().copied().collect();
    let session_liked: HashSet<i64> = params.session_liked_artists.iter().copied().collect();
    let session_skipped: HashSet<i64> = params.session_skipped_artists.iter().copied().collect();
    let liked_set: HashSet<&str> = profile.liked_track_ids.iter().map(|s| s.as_str()).collect();
    let heard_set: HashSet<&str> = profile.all_heard_track_ids.iter().map(|s| s.as_str()).collect();

    // Hard exclusions: explicit exclude_ids + disliked + early-skipped (60d) + just-served in-memory ring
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

    // Soft/14-day Wave Memory exclusion (tracks you already heard in Wave)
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

    // Optional anchor artist ("Волна по исполнителю")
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
    let seed_name_map: HashMap<i64, String> = base_seeds
        .iter()
        .map(|a| (a.id, a.name.clone()))
        .collect();

    // Cold-start fallback ONLY when user has 0 taste seeds at all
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
            // Ensure anchor name is populated if empty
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
        // Neutral global + regional discovery chart for brand new accounts (no Chaykovsky!)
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

    let lfm_key = params.lastfm_api_key.as_deref();

    // --- Parallel Stage 1: Artist Radio + 1-hop Related Graph + Seed Deep Top Tracks ---
    let radio_seeds: Vec<SeedArtist> = sampled_seeds.iter().take(4).cloned().collect();
    let graph_seeds: Vec<SeedArtist> = sampled_seeds.iter().take(6).cloned().collect();
    let top_seeds: Vec<SeedArtist> = if params.character == "discovery" {
        vec![]
    } else {
        sampled_seeds.iter().take(4).cloned().collect()
    };

    let (radio_results, graph_results, seed_top_results) = tokio::join!(
        futures_util::future::join_all(radio_seeds.iter().map(|s| async move {
            let list = catalog
                .fetch_deezer(format!("/artist/{}/radio?limit=40", s.id))
                .await
                .ok()
                .and_then(|v| v.get("data").and_then(|d| d.as_array()).cloned())
                .unwrap_or_default();
            (s.clone(), list)
        })),
        futures_util::future::join_all(graph_seeds.iter().map(|s| async move {
            let nbrs = get_artist_neighbors(catalog, db, s.id, &s.name, lfm_key).await;
            (s.clone(), nbrs)
        })),
        futures_util::future::join_all(top_seeds.iter().map(|s| async move {
            let list = catalog.fetch_artist_top_tracks(s.id, 30).await;
            (s.clone(), list)
        }))
    );

    // Build collaborative overlap map for 1-hop neighbors
    struct NeighborAgg {
        artist_id: i64,
        name: String,
        overlap: usize,
        weight_sum: f64,
        via_seed_name: String,
    }
    let mut neighbor_map: HashMap<i64, NeighborAgg> = HashMap::new();
    for (seed, nbrs) in &graph_results {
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
                })
                .or_insert_with(|| NeighborAgg {
                    artist_id: n.artist_id,
                    name: n.name.clone(),
                    overlap: 1,
                    weight_sum: n.weight,
                    via_seed_name: seed.name.clone(),
                });
        }
    }

    // Rank 1-hop neighbors by collaborative overlap + freshness (fatigue) + precomputed stochastic jitter
    // IMPORTANT: Never call rng inside sort_by — Rust's driftsort panics if the comparator isn't a strict total order!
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
                let score = (n.overlap as f64 * 2.2 + n.weight_sum) / (1.0 + 0.5 * f)
                    + rng.gen_range(0.0..1.4);
                (n, score)
            })
            .collect()
    };
    ranked_neighbors.sort_by(|a, b| b.1.total_cmp(&a.1));
    let ranked_neighbors: Vec<NeighborAgg> = ranked_neighbors.into_iter().map(|(n, _)| n).collect();

    // --- Parallel Stage 2: Neighbor Top Tracks + 2-hop Expansion for Discovery/Balance ---
    let neighbor_pick_count = match params.character.as_str() {
        "discovery" => 7,
        "familiar" => 3,
        _ => 5,
    };
    let chosen_neighbors: Vec<(i64, String, usize, String)> = ranked_neighbors
        .iter()
        .take(neighbor_pick_count)
        .map(|n| (n.artist_id, n.name.clone(), n.overlap, n.via_seed_name.clone()))
        .collect();

    // 2-hop expansion for deeper discovery
    let two_hop_anchors: Vec<(i64, String)> = if params.character != "familiar" {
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
            |(aid, aname, overlap, via)| async move {
                let list = catalog.fetch_artist_top_tracks(*aid, 20).await;
                (*aid, aname.clone(), *overlap, via.clone(), list)
            }
        )),
        futures_util::future::join_all(two_hop_anchors.iter().map(|(aid, aname)| async move {
            let nbrs = get_artist_neighbors(catalog, db, *aid, aname, None).await;
            (aname.clone(), nbrs)
        }))
    );

    // Fetch top tracks for up to 3 fresh 2-hop artists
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

    // --- Assemble Candidate Pool with Smart Deduplication & Hard Filtering ---
    let mut raw_candidates: Vec<Candidate> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_isrc: HashSet<String> = HashSet::new();
    let mut seen_sig: HashSet<String> = HashSet::new();

    // Safety net: if strict cooldown left < 12 candidates (very small library + long session),
    // fetch fresh tracks from Deezer charts filtered by language as gentle expansion (still never repeating current session!).
    let mut need_fallback = false;
    {
        let mut push_candidate = |track: Track,
                                  base_score: f64,
                                  source_kind: &'static str,
                                  reason: String,
                                  allow_wave_cooldown: bool| {
            if track.id.is_empty() || track.title.trim().is_empty() {
                return;
            }
            if track.duration_sec > 0.0 && (track.duration_sec < 45.0 || track.duration_sec > 900.0)
            {
                return;
            }
            if is_noise_track(&track.title) {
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
            if !seen_ids.insert(track.id.clone()) {
                return;
            }
            if !track.isrc.is_empty() && !seen_isrc.insert(track.isrc.clone()) {
                return;
            }
            let sig = format!("{}|{}", artist_key(&track.artist), norm_title(&track.title));
            if sig.len() > 2 && !seen_sig.insert(sig) {
                return;
            }
            let is_familiar_artist = seed_id_set.contains(&track.artist_id);
            raw_candidates.push(Candidate {
                track,
                base_score,
                source_kind,
                reason,
                is_familiar_artist,
                is_heard_track: is_heard,
            });
        };

        // 1. Forgotten favorites (for familiar & balanced touchpoints)
        if params.character != "discovery" {
            let mut forgotten = profile.forgotten_favorites.clone();
            forgotten.shuffle(&mut rand::thread_rng());
            for t in forgotten.into_iter().take(12) {
                push_candidate(t, 2.9, "forgotten", "Давно не слушали".into(), false);
            }
        }

        // 2. Deezer Artist Radio candidates (rich stylistic mix!)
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
                push_candidate(t, bonus, "radio", reason.clone(), false);
            }
        }

        // 3. 1-hop Collaborative Overlap Neighbors
        for (_aid, _aname, overlap, via_seed, list) in neighbor_tops {
            let reason = if overlap >= 2 {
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
                    reason.clone(),
                    false,
                );
            }
        }

        // 4. 2-hop Discovery Neighbors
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
                push_candidate(t, 2.0, "related_2hop", reason.clone(), false);
            }
        }

        // 5. Deep Cuts from user's own sampled seed artists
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
                push_candidate(t, deep_bonus, "deep_cut", reason.clone(), false);
            }
        }
    }

    if raw_candidates.len() < 12 {
        need_fallback = true;
    }
    if need_fallback {
        if let Ok(val) = catalog.fetch_deezer("/chart/0/tracks?limit=40").await {
            if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                let mut fallback_tracks: Vec<Track> = arr
                    .iter()
                    .map(|r| catalog.normalize_deezer_track(r))
                    .collect();
                fallback_tracks.shuffle(&mut rand::thread_rng());
                for t in fallback_tracks {
                    if t.id.is_empty()
                        || is_noise_track(&t.title)
                        || hard_exclude.contains(&t.id)
                        || disliked_tracks.contains(t.id.as_str())
                        || disliked_artists.contains(&t.artist_id)
                        || !seen_ids.insert(t.id.clone())
                    {
                        continue;
                    }
                    let is_heard = heard_set.contains(t.id.as_str()) || liked_set.contains(t.id.as_str());
                    if params.character == "discovery" && is_heard {
                        continue;
                    }
                    raw_candidates.push(Candidate {
                        track: t,
                        base_score: 0.9,
                        source_kind: "cold_start",
                        reason: "Новое в потоке".into(),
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

    // --- Stage 3: Audio Feature Enrichment (BPM / Gain / Last.fm Tags) when mood != "any" ---
    let mut features_map: HashMap<String, TrackFeatures> = HashMap::new();
    if params.mood != "any" && !raw_candidates.is_empty() {
        let candidate_ids: Vec<String> = raw_candidates.iter().map(|c| c.track.id.clone()).collect();
        features_map = db.get_track_features_batch(&candidate_ids);

        // Enrich up to 24 uncached Deezer tracks in parallel (cached forever in SQLite!)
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
                let tags = if let Some(key) = lfm_key {
                    fetch_lastfm_track_tags(catalog, key, &t.artist, &t.title).await
                } else {
                    vec![]
                };
                Some(TrackFeatures {
                    track_id: t.id,
                    bpm,
                    gain,
                    release_year,
                    rank,
                    tags,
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
        &profile.wave_recent_artist_counts,
        &session_liked,
        &session_skipped,
        catalog,
    );

    // Record served track IDs in short-term in-memory ring so rapid re-launches never duplicate!
    let served_ids: Vec<String> = selected.iter().map(|(t, _)| t.id.clone()).collect();
    catalog.remember_served_wave_ids(&served_ids);

    // Attach `wave_reason` directly onto serialized track objects for transparent UI display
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

    // Ensure seed_name_map doesn't warn unused
    let _ = seed_name_map;

    Ok(json!({
        "session_id": params.session_id,
        "character": params.character,
        "mood": params.mood,
        "language": params.language,
        "personalized": is_personalized,
        "basis_artists": basis_artists,
        "tracks": tracks_json,
    }))
}

/// Suggest popular + personalized artists for the Settings Favorite Artists picker.
pub async fn get_artist_suggestions(
    catalog: &CatalogService,
    profile: &UserProfile,
    index: usize,
) -> Result<Value> {
    let mut out: Vec<CatalogArtist> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    let mut seen_names: HashSet<String> = HashSet::new();

    if index == 0 {
        // First show artists related to what the user already likes + chart artists
        let seed_ids: Vec<i64> = profile.seed_artists.iter().take(4).map(|a| a.id).collect();
        let (seed_details, rel_lists, chart) = tokio::join!(
            futures_util::future::join_all(
                seed_ids
                    .iter()
                    .map(|id| catalog.fetch_deezer(format!("/artist/{id}")))
            ),
            futures_util::future::join_all(
                seed_ids
                    .iter()
                    .take(3)
                    .map(|id| catalog.fetch_deezer(format!("/artist/{id}/related?limit=8")))
            ),
            catalog.fetch_deezer("/chart/0/artists?limit=30")
        );

        let mut push_unique = |a: CatalogArtist| {
            let name_key = a.name.trim().to_lowercase();
            if a.id > 0 && !name_key.is_empty() && seen.insert(a.id) && seen_names.insert(name_key) {
                out.push(a);
            }
        };

        for res in seed_details {
            if let Ok(raw) = res {
                push_unique(CatalogService::normalize_deezer_artist_pub(&raw));
            }
        }
        for res in rel_lists {
            if let Ok(val) = res {
                if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                    for raw in arr {
                        push_unique(CatalogService::normalize_deezer_artist_pub(raw));
                    }
                }
            }
        }
        if let Ok(val) = chart {
            if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                for raw in arr {
                    push_unique(CatalogService::normalize_deezer_artist_pub(raw));
                }
            }
        }
        let next_index = if out.len() >= 18 { Some(24usize) } else { None };
        out.truncate(30);
        return Ok(json!({ "artists": out, "next_index": next_index }));
    }

    // Subsequent pages: pull from Deezer chart artists offset
    let val = catalog
        .fetch_deezer(format!("/chart/0/artists?limit=24&index={index}"))
        .await
        .unwrap_or_else(|_| json!({ "data": [] }));
    if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
        for raw in arr {
            let a = CatalogService::normalize_deezer_artist_pub(raw);
            if a.id > 0 && !a.name.is_empty() && seen.insert(a.id) {
                out.push(a);
            }
        }
    }
    let next_index = if out.len() >= 20 && index < 96 {
        Some(index + 24)
    } else {
        None
    };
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
    fn test_calm_mood_prefers_slow_soft_tracks_not_high_bpm() {
        let slow = mk_track("dz:1", 10, "Mariah Carey", "We Belong Together (Acoustic)");
        let fast = mk_track("dz:2", 10, "Mariah Carey", "Upbeat Club Remix");
        let slow_f = TrackFeatures {
            track_id: "dz:1".into(),
            bpm: 72.0,
            gain: -6.2,
            release_year: 2005,
            rank: 500_000,
            tags: vec!["ballad".into(), "chill".into()],
        };
        let fast_f = TrackFeatures {
            track_id: "dz:2".into(),
            bpm: 138.0,
            gain: -12.1,
            release_year: 2020,
            rank: 500_000,
            tags: vec!["dance".into(), "energetic".into()],
        };
        assert!(score_mood(&slow, Some(&slow_f), "calm") > score_mood(&fast, Some(&fast_f), "calm") + 4.0);
        assert!(score_mood(&fast, Some(&fast_f), "energetic") > score_mood(&slow, Some(&slow_f), "energetic") + 4.0);
    }

    #[test]
    fn test_diverse_wave_enforces_artist_spacing_and_cap() {
        let client = reqwest::Client::new();
        let catalog = CatalogService::new(client);
        let mut cands = Vec::new();
        // 8 tracks from artist 1, plus 1 track each from artists 2..20
        for i in 1..=8 {
            cands.push(Candidate {
                track: mk_track(&format!("dz:10{i}"), 1, "Artist One", &format!("Song {i}")),
                base_score: 5.0,
                source_kind: "radio",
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
        q2.insert("mood".into(), "discovery".into());
        let p2 = WaveParams::from_query(&q2, None);
        assert_eq!(p2.character, "discovery");
        assert_eq!(p2.mood, "any");
    }

    #[test]
    fn test_neighbor_ranking_precomputed_jitter_never_panics() {
        // Regression test: sorting 100 neighbors with precomputed stochastic scores must never panic in driftsort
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
