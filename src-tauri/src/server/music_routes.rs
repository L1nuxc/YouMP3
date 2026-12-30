use crate::db::{MusicDb, PlayMeta};
use crate::models::{Contributor, SeedArtist, TasteArtist, Track, UserProfile};
use crate::services::catalog_providers::CatalogProviders;
use crate::services::identity;
use crate::services::import_external;
use crate::services::lyrics;
use crate::services::wave::{self, WaveParams};
use crate::utils::now_ms;
use crate::{AppState, ProfileState};
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query};
use axum::Extension;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::fs;
use url::Url;

const COVER_ALLOWLIST: &[&str] = &[
    "https://avatars.yandex.net/",
    "https://is1-ssl.mzstatic.com/",
    "https://e-cdns-images.dzcdn.net/",
    "https://cdns-images.dzcdn.net/",
    "https://cdn-images.dzcdn.net/",
    "https://api.deezer.com/",
    "https://i.ytimg.com/",
    "https://lh3.googleusercontent.com/",
    "https://yt3.googleusercontent.com/",
    "https://yt3.ggpht.com/",
    "https://i1.sndcdn.com/",
];

static PL_COVER_FILE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[a-zA-Z0-9_-]{1,80}\.(jpg|png|webp)$").unwrap());
static PL_ID_SAFE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[a-zA-Z0-9_-]{1,80}$").unwrap());
static DATA_URL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^data:image/(jpeg|jpg|png|webp);base64,([A-Za-z0-9+/=]+)$").unwrap());

fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn pick_mode<'a>(_headers: &'a HeaderMap, _params: &'a HashMap<String, String>) -> &'static str {
    "listener"
}

fn get_profile<'a>(state: &'a AppState, _mode: &str) -> &'a ProfileState {
    &state.listener
}

fn maybe_schedule_sync(state: &AppState, _mode: &str) {
    state.firebase_sync.schedule_push();
}

fn parse_json_body(bytes: &[u8], optional: bool) -> Result<Value, Response> {
    if bytes.is_empty() && optional {
        return Ok(json!({}));
    }
    let v: Value = serde_json::from_slice(bytes)
        .map_err(|_| json_err(StatusCode::BAD_REQUEST, "Ожидается объект JSON"))?;
    if !v.is_object() {
        return Err(json_err(StatusCode::BAD_REQUEST, "Ожидается объект JSON"));
    }
    Ok(v)
}

fn track_from_json(v: &Value, fallback_id: Option<&str>) -> Option<Track> {
    let obj = v.as_object()?;
    let id = obj
        .get("id")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            obj.get("deezer_id")
                .and_then(|x| x.as_i64())
                .filter(|&n| n > 0)
                .map(|n| format!("dz:{n}"))
        })
        .or_else(|| fallback_id.map(|s| s.to_string()))?;
    let source = obj
        .get("source")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            if id.starts_with("dz:") {
                "deezer".into()
            } else if id.starts_with("ym:") {
                "yandex".into()
            } else if id.starts_with("it:") {
                "itunes".into()
            } else if id.starts_with("yt:") {
                "youtube".into()
            } else if id.starts_with("sc:") {
                "soundcloud".into()
            } else {
                "local".into()
            }
        });
    let contributors = obj
        .get("contributors")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let name = c.get("name")?.as_str()?.trim().to_string();
                    if name.is_empty() {
                        None
                    } else {
                        Some(Contributor {
                            id: c.get("id").and_then(|i| i.as_i64()).unwrap_or(0),
                            name,
                        })
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    Some(Track {
        id: id.clone(),
        source,
        deezer_id: obj
            .get("deezer_id")
            .and_then(|x| x.as_i64())
            .unwrap_or_else(|| id.strip_prefix("dz:").and_then(|s| s.parse().ok()).unwrap_or(0)),
        title: obj
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        artist: obj
            .get("artist")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        artist_id: obj.get("artist_id").and_then(|x| x.as_i64()).unwrap_or(0),
        contributors,
        album: obj
            .get("album")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        album_id: obj.get("album_id").and_then(|x| x.as_i64()).unwrap_or(0),
        duration_sec: obj
            .get("duration_sec")
            .and_then(|x| x.as_f64())
            .unwrap_or(0.0),
        cover_url: obj
            .get("cover_url")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        isrc: obj
            .get("isrc")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        is_explicit: obj
            .get("is_explicit")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        source_url: obj
            .get("source_url")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        job_id: obj
            .get("job_id")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        is_favorite: obj
            .get("is_favorite")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        added_at: obj.get("added_at").and_then(|x| x.as_i64()).unwrap_or(0),
        disc_number: obj
            .get("disc_number")
            .or_else(|| obj.get("disk_number"))
            .and_then(|x| x.as_i64()),
        track_position: obj.get("track_position").and_then(|x| x.as_i64()),
        canonical_id: obj.get("canonical_id").and_then(|x| x.as_str()).map(|s| s.to_string()),
        source_label: obj.get("source_label").and_then(|x| x.as_str()).map(|s| s.to_string()),
        release_tier: obj.get("release_tier").and_then(|x| x.as_str()).map(|s| s.to_string()),
        uploader: obj.get("uploader").and_then(|x| x.as_str()).map(|s| s.to_string()),
        version_tag: obj.get("version_tag").and_then(|x| x.as_str()).map(|s| s.to_string()),
        playable: obj.get("playable").and_then(|x| x.as_bool()),
        ..Default::default()
    })
}

async fn resolve_track_record(
    state: &AppState,
    db: &MusicDb,
    id: &str,
    body_track: Option<&Value>,
    params: &HashMap<String, String>,
) -> Option<Track> {
    if let Some(bt) = body_track {
        if let Some(t) = track_from_json(bt, Some(id)) {
            if let Ok(saved) = db.upsert_track(&t) {
                return Some(saved);
            }
        }
    }
    if let Some(existing) = db.get_track(id) {
        return Some(existing);
    }
    let title = params.get("title").map(|s| s.as_str()).unwrap_or("");
    let source_url = params.get("source_url").map(|s| s.as_str()).unwrap_or("");
    if !title.is_empty() || !source_url.is_empty() {
        let source = if id.starts_with("dz:") {
            "deezer"
        } else if id.starts_with("ym:") {
            "yandex"
        } else if id.starts_with("it:") {
            "itunes"
        } else if id.starts_with("sc:") {
            "soundcloud"
        } else if id.starts_with("yt:") {
            "youtube"
        } else if source_url.contains("soundcloud.com") {
            "soundcloud"
        } else {
            "youtube"
        };
        let dur = params
            .get("duration")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|d| d.is_finite())
            .unwrap_or(0.0);
        let t = Track {
            id: id.to_string(),
            source: source.to_string(),
            deezer_id: id.strip_prefix("dz:").and_then(|s| s.parse().ok()).unwrap_or(0),
            title: if title.is_empty() {
                "Без названия".to_string()
            } else {
                title.to_string()
            },
            artist: params.get("artist").cloned().unwrap_or_default(),
            album: params.get("album").cloned().unwrap_or_default(),
            duration_sec: dur,
            source_url: source_url.to_string(),
            ..Default::default()
        };
        if let Ok(saved) = db.upsert_track(&t) {
            return Some(saved);
        }
    }
    if id.starts_with("dz:")
        || id.starts_with("ym:")
        || id.starts_with("it:")
        || id.starts_with("yt:")
        || id.starts_with("sc:")
    {
        if let Ok(fetched) = state.catalog.get_track(id).await {
            if let Ok(saved) = db.upsert_track(&fetched) {
                return Some(saved);
            }
        }
    }
    None
}

pub fn build_user_profile(db: &MusicDb) -> UserProfile {
    let now = now_ms();
    let mut artist_scores: HashMap<i64, (String, f64)> = HashMap::new();
    let mut add_artist = |id: i64, name: &str, weight: f64| {
        if id <= 0 {
            return;
        }
        artist_scores
            .entry(id)
            .and_modify(|e| {
                e.1 += weight;
                if e.0.is_empty() && !name.is_empty() {
                    e.0 = name.to_string();
                }
            })
            .or_insert_with(|| (name.to_string(), weight));
    };

    let mut album_ids = Vec::new();
    let mut seen_alb = HashSet::new();
    let mut add_album = |id: i64| {
        if id > 0 && seen_alb.insert(id) {
            album_ids.push(id);
        }
    };

    let taste_artists = db.get_taste_artists();
    let favorites = db.get_favorites();
    let playlists = db.get_playlists();
    let followed = db.get_followed_artists();
    let saved_albums = db.get_saved_albums();
    let history = db.get_history(200);
    let dislikes = db.get_dislikes();
    let search_history = db.get_search_history(15);

    let disliked_track_ids: Vec<String> = dislikes
        .iter()
        .filter(|d| d.kind == "track" && !d.track_id.is_empty())
        .map(|d| d.track_id.clone())
        .collect();
    let disliked_artist_ids: Vec<i64> = dislikes
        .iter()
        .filter(|d| d.kind == "artist" && d.artist_id > 0)
        .map(|d| d.artist_id)
        .collect();
    let disliked_artist_set: HashSet<i64> = disliked_artist_ids.iter().copied().collect();
    let disliked_track_set: HashSet<&str> = disliked_track_ids.iter().map(|s| s.as_str()).collect();

    // 1. Explicit Settings Taste Artists (strongest intentional signal!)
    let taste_artist_ids: Vec<i64> = taste_artists.iter().map(|a| a.id).collect();
    for a in &taste_artists {
        add_artist(a.id, &a.name, 14.0);
    }

    // 2. Followed Artists
    for a in &followed {
        add_artist(a.artist_id, &a.name, 8.0);
    }

    // 3. Favorites (capped per artist at +20 so one heavily-liked album doesn't monopolize)
    let mut fav_artist_cap: HashMap<i64, f64> = HashMap::new();
    for t in &favorites {
        if t.artist_id > 0 {
            let acc = fav_artist_cap.entry(t.artist_id).or_insert(0.0);
            if *acc < 20.0 {
                let delta = (5.0_f64).min(20.0 - *acc);
                *acc += delta;
                add_artist(t.artist_id, &t.artist, delta);
            }
        }
        for c in &t.contributors {
            if c.id > 0 && c.id != t.artist_id {
                let acc = fav_artist_cap.entry(c.id).or_insert(0.0);
                if *acc < 12.0 {
                    let delta = (2.5_f64).min(12.0 - *acc);
                    *acc += delta;
                    add_artist(c.id, &c.name, delta);
                }
            }
        }
        add_album(t.album_id);
    }

    // 4. User Playlists (capped per artist at +12)
    let mut pl_artist_cap: HashMap<i64, f64> = HashMap::new();
    for pl in &playlists {
        for t in &pl.tracks {
            if t.artist_id > 0 {
                let acc = pl_artist_cap.entry(t.artist_id).or_insert(0.0);
                if *acc < 12.0 {
                    let delta = (3.0_f64).min(12.0 - *acc);
                    *acc += delta;
                    add_artist(t.artist_id, &t.artist, delta);
                }
            }
            for c in &t.contributors {
                if c.id > 0 && c.id != t.artist_id {
                    let acc = pl_artist_cap.entry(c.id).or_insert(0.0);
                    if *acc < 8.0 {
                        let delta = (1.5_f64).min(8.0 - *acc);
                        *acc += delta;
                        add_artist(c.id, &c.name, delta);
                    }
                }
            }
        }
    }

    // 5. Saved Albums
    for alb in &saved_albums {
        add_artist(alb.artist_id, &alb.artist, 4.0);
        add_album(alb.album_id);
    }

    // 6. Behavioral Listening History with 21-day half-life time decay
    let mut completed_counts: HashMap<String, usize> = HashMap::new();
    let mut recent_played_14d: HashSet<String> = HashSet::new();
    let cutoff_14d = now - 14 * 24 * 60 * 60 * 1000;
    for (i, h) in history.iter().enumerate() {
        if matches!(h.outcome.as_str(), "played" | "completed") && h.played_at >= cutoff_14d {
            recent_played_14d.insert(h.track.id.clone());
        }
        let aid = h.track.artist_id;
        if aid <= 0 {
            continue;
        }
        let age_days = ((now - h.played_at).max(0) as f64) / 86_400_000.0;
        let decay = (0.5_f64).powf(age_days / 21.0).max(0.25);
        match h.outcome.as_str() {
            "early_skip" | "mid_skip" => continue,
            "completed" => {
                let c = completed_counts.entry(h.track.id.clone()).or_insert(0);
                *c += 1;
                let base = if *c > 1 { 4.0 } else { 2.8 };
                add_artist(aid, &h.track.artist, base * decay);
                if i < 16 {
                    add_album(h.track.album_id);
                }
            }
            "played" => {
                add_artist(aid, &h.track.artist, 1.4 * decay);
                if i < 16 {
                    add_album(h.track.album_id);
                }
            }
            _ => {}
        }
    }

    // Forgotten favorites: liked tracks not played in the last 14 days
    let forgotten_favorites: Vec<Track> = favorites
        .iter()
        .filter(|t| {
            !recent_played_14d.contains(&t.id)
                && !disliked_track_set.contains(t.id.as_str())
                && !disliked_artist_set.contains(&t.artist_id)
        })
        .take(30)
        .cloned()
        .collect();

    let mut seed_artists: Vec<SeedArtist> = artist_scores
        .into_iter()
        .filter(|(id, (_, w))| *w > 0.5 && !disliked_artist_set.contains(id))
        .map(|(id, (name, w))| SeedArtist {
            id,
            name,
            weight: w.round().max(1.0) as i64,
        })
        .collect();
    seed_artists.sort_by(|a, b| b.weight.cmp(&a.weight));
    album_ids.truncate(24);

    // Wave Memory cooldowns & artist fatigue
    let wave_recent_track_ids = db.get_wave_recent_track_ids(now - 14 * 86_400_000, 400);
    let wave_recent_artist_counts = db.get_wave_recent_artist_counts(now - 2 * 86_400_000);
    let all_heard_track_ids = db.get_all_heard_track_ids(2500);

    UserProfile {
        seed_artists,
        seed_album_ids: album_ids,
        liked_track_ids: favorites.into_iter().map(|t| t.id).collect(),
        recent_track_ids: history.into_iter().filter(|h| matches!(h.outcome.as_str(), "played" | "completed"))
            .take(60).map(|h| h.track.id).collect(),
        disliked_track_ids,
        disliked_artist_ids,
        taste_artist_ids,
        wave_recent_track_ids,
        wave_recent_artist_counts,
        all_heard_track_ids,
        forgotten_favorites,
        recent_searches: search_history.into_iter().map(|s| s.query).collect(),
    }
}

fn is_allowed_cover_url(raw: &str) -> bool {
    let Ok(u) = Url::parse(raw) else {
        return false;
    };
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() || u.port().is_some() {
        return false;
    }
    let href = u.as_str();
    COVER_ALLOWLIST.iter().any(|p| href.starts_with(p))
}

// --- Catalog endpoints ---

pub async fn catalog_search(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let q = params.get("q").map(|s| s.trim()).unwrap_or("");
    let kind = params.get("type").map(|s| s.as_str()).unwrap_or("all");
    let saved_sources = state
        .preferences
        .read()
        .get("catalog-sources")
        .cloned();
    let providers = CatalogProviders::from_query_or_pref(
        params.get("sources").map(String::as_str),
        saved_sources.as_deref(),
    );
    if kind == "tracks" && params.contains_key("index") {
        let Some(index) = params["index"].parse::<usize>().ok().filter(|n| *n <= 100_000) else {
            return json_err(StatusCode::BAD_REQUEST, "Некорректная позиция поиска".to_string());
        };
        return match state
            .catalog
            .search_track_page_with_providers(q, index, providers)
            .await
        {
            Ok(page) => Json(page).into_response(),
            Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
        };
    }
    if q.chars().count() >= 2 && params.get("record").map(|s| s.as_str()) != Some("0") {
        profile.db.record_search(q);
    }
    match state
        .catalog
        .search_catalog_with_providers(q, kind, providers)
        .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn music_migration_dry_run(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let report = identity::dry_run_library_migration(&profile.db);
    Json(json!(report)).into_response()
}

pub async fn music_migration_apply(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    match identity::apply_library_migration(&profile.db) {
        Ok(res) => Json(json!(res)).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn music_migration_rollback(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let val = parse_json_body(&body, true).unwrap_or_else(|_| json!({}));
    let run_id = val.get("run_id").and_then(|v| v.as_str());
    match identity::rollback_library_migration(&profile.db, run_id) {
        Ok(id) => Json(json!({ "ok": true, "run_id": id })).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn catalog_charts(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let up = build_user_profile(&profile.db);
    match state.catalog.get_charts(&up).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn catalog_home(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let up = build_user_profile(&profile.db);
    let gid = params
        .get("genre")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let refresh = params.get("refresh").map(|s| s.as_str()) == Some("1");
    // Editorial browsing uses the chosen genre, without resolving retired provider IDs.
    if let Some(name) = crate::services::catalog::CatalogService::home_genre_name(gid) {
        let tracks = wave::fetch_yandex_curated_playlists(
            &state.catalog, &profile.db, &format!("home:genre:{gid}"), &[name], 0, false,
        ).await;
        return Json(state.catalog.editorial_feed(gid, &up, tracks)).into_response();
    }
    if up.seed_artists.is_empty() {
        let chart = state.catalog.get_charts(&up).await.unwrap_or_default();
        let tracks = chart.get("tracks").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|t| serde_json::from_value(t.clone()).ok()).collect();
        return Json(state.catalog.editorial_feed(0, &up, tracks)).into_response();
    }
    match state.catalog.get_home_feed(gid, &up, refresh).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn catalog_mix(
    Extension(state): Extension<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let ids: Vec<String> = params
        .get("artists")
        .map(|s| {
            s.split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default();
    match state.catalog.get_artist_mix(&ids).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn catalog_wave(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let up = build_user_profile(&profile.db);
    let mut prefs=state.preferences.read().clone();
    let _=profile.db.music_prefs(&mut prefs,None);
    let saved_sources=prefs.get("wave-sources").cloned();
    let wave_params = WaveParams::from_query(&params, saved_sources.as_deref());
    match wave::generate_personal_wave(&state.catalog, &profile.db, &up, &wave_params).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn catalog_artist_suggestions(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let up = build_user_profile(&profile.db);
    let index = params
        .get("index")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    match wave::get_artist_suggestions(&state.catalog, &up, index).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn catalog_artist_related(
    Extension(state): Extension<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match state.catalog.get_related_artists_list(&id).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn music_taste_artists_get(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let artists = profile.db.get_taste_artists();
    Json(json!({ "artists": artists })).into_response()
}

pub async fn music_taste_artists_put(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };

    let mut list: Vec<TasteArtist> = Vec::new();
    if let Some(arr) = val.get("artists").and_then(|v| v.as_array()) {
        if arr.len() > 500 {
            return json_err(StatusCode::BAD_REQUEST, "Выберите не больше 500 исполнителей.");
        }
        for (pos, item) in arr.iter().enumerate() {
            let id = item
                .get("id")
                .or_else(|| item.get("artist_id"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if id <= 0 {
                continue;
            }
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let picture_url = item
                .get("picture_url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            list.push(TasteArtist {
                id,
                name,
                picture_url,
                position: pos as i64,
            });
        }
    } else if let Some(ids) = val.get("artist_ids").and_then(|v| v.as_array()) {
        if ids.len() > 500 {
            return json_err(StatusCode::BAD_REQUEST, "Выберите не больше 500 исполнителей.");
        }
        for (pos, raw_id) in ids.iter().enumerate() {
            let id = raw_id.as_i64().unwrap_or(0);
            if id <= 0 {
                continue;
            }
            if let Ok(val) = state.catalog.get_artist(&id.to_string()).await {
                if let Some(a) = val.get("artist") {
                    let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let picture_url = a.get("picture_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    if !name.is_empty() {
                        list.push(TasteArtist {
                            id,
                            name,
                            picture_url,
                            position: pos as i64,
                        });
                    }
                }
            }
        }
    }

    match profile.db.set_taste_artists(&list) {
        Ok(saved) => {
            maybe_schedule_sync(&state, mode);
            Json(json!({ "artists": saved })).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn catalog_playlist(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let up = build_user_profile(&profile.db);
    match state.catalog.get_catalog_playlist(&id, &up).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_err(StatusCode::NOT_FOUND, e.to_string()),
    }
}

pub async fn catalog_artist(
    Extension(state): Extension<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let saved_sources = state
        .preferences
        .read()
        .get("catalog-sources")
        .cloned();
    let providers = CatalogProviders::from_query_or_pref(
        params.get("sources").map(String::as_str),
        saved_sources.as_deref(),
    );
    let explicit_source = params
        .get("source")
        .or_else(|| params.get("explicitSource"))
        .map(String::as_str);
    match state
        .catalog
        .get_artist_with_providers(&id, providers, explicit_source)
        .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => {
            // Legacy subscriptions retain their original IDs. Never redirect by name.
            if let Some(aid) = id.parse::<i64>().ok().filter(|n| *n > 0) {
                let db = &state.listener.db;
                let followed = db.get_followed_artists().into_iter().find(|a| a.artist_id == aid);
                let tracks = db.local_artist_tracks(aid);
                let albums: Vec<_> = db.get_saved_albums().into_iter()
                    .filter(|album| album.artist_id == aid).collect();
                let name = followed.as_ref().map(|a| &a.name)
                    .or_else(|| tracks.first().map(|t| &t.artist))
                    .or_else(|| albums.first().map(|a| &a.artist));
                if let Some(name) = name {
                    return Json(json!({
                        "artist": { "id": aid, "name": name,
                            "picture_url": followed.as_ref().map(|a| &a.picture_url) },
                        "popularTracks": tracks,
                        "topTracks": tracks,
                        "allTracks": tracks,
                        "albums": albums, "related": [], "offline": true
                    })).into_response();
                }
            }
            json_err(StatusCode::BAD_GATEWAY, e.to_string())
        }
    }
}

pub async fn catalog_artist_tracks(
    Extension(state): Extension<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let page = params
        .get("page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0)
        .min(100);
    let page_size = params
        .get("page_size")
        .or_else(|| params.get("limit"))
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(50);
    let cursor = params.get("cursor").map(String::as_str);
    match state
        .catalog
        .get_artist_tracks_page(&id, page, page_size, cursor)
        .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn catalog_artist_supplements(
    Extension(state): Extension<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let saved_sources = state
        .preferences
        .read()
        .get("catalog-sources")
        .cloned();
    let providers = CatalogProviders::from_query_or_pref(
        params.get("sources").map(String::as_str),
        saved_sources.as_deref(),
    );
    match state.catalog.get_artist_supplements(&id, providers).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn catalog_album(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    match state.catalog.get_album(&id).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => {
            if let Ok(aid) = id.parse::<i64>() {
                if let Some(saved) = profile.db.get_saved_album(aid) {
                    let tracks = profile.db.get_album_tracks(aid);
                    return Json(json!({ "album": saved, "tracks": tracks, "offline": true }))
                        .into_response();
                }
            }
            json_err(StatusCode::BAD_GATEWAY, e.to_string())
        }
    }
}

pub async fn catalog_track(
    Extension(state): Extension<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match state.catalog.get_track(&id).await {
        Ok(t) => {
            if state.listener.db.get_track(&t.id).is_some() {
                let _ = state.listener.db.upsert_track(&t);
            }
            Json(t).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

// --- Music endpoints ---

pub async fn music_prepare(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(arr) = val.get("tracks").and_then(|v| v.as_array()) else {
        return json_err(StatusCode::BAD_REQUEST, "Ожидается массив tracks");
    };
    let tracks: Vec<Track> = arr.iter().filter_map(|v| track_from_json(v, None)).collect();
    let full_ids = val.get("queue").and_then(Value::as_bool).unwrap_or(false).then(|| {
        val.get("fullIds").and_then(Value::as_array).into_iter().flatten()
            .take(3).filter_map(Value::as_str).map(str::to_owned).collect()
    });
    profile.resolver.prepare_tracks(tracks, full_ids);
    (StatusCode::ACCEPTED, Json(json!({ "ok": true }))).into_response()
}

pub async fn music_stream(
    Extension(state): Extension<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let Some(track) = resolve_track_record(&state, &profile.db, &id, None, &params).await else {
        return json_err(StatusCode::NOT_FOUND, "Трек не найден");
    };
    let refresh = params.get("refresh").map(|s| s.as_str()) == Some("1");
    match profile
        .resolver
        .stream_track(&method, &headers, &track, refresh)
        .await
    {
        Ok(resp) => resp,
        Err((st, msg)) => json_err(st, msg),
    }
}

pub async fn music_sources_get(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let Some(track) = resolve_track_record(&state, &profile.db, &id, None, &params).await else {
        return json_err(StatusCode::NOT_FOUND, "Трек не найден");
    };
    match profile.resolver.list_candidates(&track).await {
        Ok(candidates) => Json(json!({ "candidates": candidates })).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn music_sources_post(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(track) =
        resolve_track_record(&state, &profile.db, &id, val.get("track"), &params).await
    else {
        return json_err(StatusCode::NOT_FOUND, "Трек не найден");
    };
    match profile.resolver.set_override(&track, &val).await {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn music_download(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let val = match parse_json_body(&body, true) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(track) =
        resolve_track_record(&state, &profile.db, &id, val.get("track"), &params).await
    else {
        return json_err(StatusCode::NOT_FOUND, "Трек не найден");
    };

    let (page_url, service) = if track.source == "soundcloud"
        || track.source_url.to_lowercase().contains("soundcloud.com")
    {
        (track.source_url.clone(), "soundcloud".to_string())
    } else if track.source == "youtube" && track.source_url.contains("youtube.com/watch?v=") {
        (track.source_url.clone(), "youtube".to_string())
    } else {
        let mapping = profile
            .resolver
            .resolve_track(&track, false)
            .await
            .ok()
            .or_else(|| profile.db.get_mapping(&track.id));
        let url = mapping
            .as_ref()
            .map(|m| m.page_url.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| track.source_url.clone());
        let srv = if mapping.as_ref().map(|m| m.provider.as_str()) == Some("soundcloud") {
            "soundcloud"
        } else {
            "youtube"
        };
        (url, srv.to_string())
    };

    if page_url.is_empty() {
        return json_err(
            StatusCode::NOT_FOUND,
            "Не удалось найти источник для скачивания",
        );
    }

    let format = val.get("format").and_then(|v| v.as_str()).unwrap_or("mp3");
    let quality = val
        .get("quality")
        .and_then(|v| {
            v.as_str()
                .map(|s| s.to_string())
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        })
        .unwrap_or_else(|| "320".to_string());

    match state
        .enqueue_catalog_download(
            mode,
            &page_url,
            &service,
            format,
            &quality,
            Some(track.title.clone()),
            Some(track.artist.clone()),
            Some(track.album.clone()),
            Some(track.cover_url.clone()),
        )
        .await
    {
        Ok((job_id, duplicate)) => {
            profile.db.set_track_job_id(&track.id, Some(&job_id));
            (
                StatusCode::ACCEPTED,
                Json(json!({ "id": job_id, "duplicate": duplicate })),
            )
                .into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn music_lyrics_get(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let Some(track) = resolve_track_record(&state, &profile.db, &id, None, &params).await else {
        return json_err(StatusCode::NOT_FOUND, "Трек не найден");
    };
    let force = params.get("force").map(|s| s.as_str()) == Some("1");
    match lyrics::get_lyrics(&state.http_client, &profile.db, &track, force).await {
        Ok(res) => Json(res).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn music_genius_get(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let Some(track) = resolve_track_record(&state, &profile.db, &id, None, &params).await else {
        return json_err(StatusCode::NOT_FOUND, "Трек не найден");
    };
    let force = params.get("force").map(|s| s.as_str()) == Some("1");
    let header_token = headers
        .get("x-genius-token")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let query_token = params
        .get("token")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let token = header_token
        .or(query_token)
        .or_else(|| {
            std::env::var("GENIUS_API_TOKEN")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            state
                .preferences
                .read()
                .get("genius-api-token")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });
    match lyrics::get_genius(&state.http_client, &profile.db, &track, token.as_deref(), force).await
    {
        Ok(res) => Json(res).into_response(),
        Err(e) => json_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

pub async fn music_genius_post(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let saved = lyrics::save_genius_from_webview(&profile.db, &id, &val);
    Json(saved).into_response()
}

pub async fn music_lyrics_patch(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let offset = val
        .get("offset_ms")
        .and_then(|v| v.as_f64())
        .unwrap_or(f64::NAN);
    match lyrics::update_lyrics_offset(&profile.db, &id, offset) {
        Ok(updated) => {
            maybe_schedule_sync(&state, mode);
            Json(updated).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn music_library(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let db = &profile.db;
    let lyrics_offsets: serde_json::Map<String, Value> = db
        .get_all_lyrics_offsets()
        .into_iter()
        .map(|(tid, ms, _)| (tid, json!(ms)))
        .collect();
    Json(json!({
        "favorites": db.get_favorites(),
        "savedTracks": db.get_saved_tracks(),
        "playlists": db.get_playlists(),
        "savedAlbums": db.get_saved_albums(),
        "followedArtists": db.get_followed_artists(),
        "tasteArtists": db.get_taste_artists(),
        "history": db.get_history(50),
        "searchHistory": db.get_search_history(15),
        "dislikes": db.get_dislikes(),
        "cachedIds": db.get_cached_track_ids(),
        "pinnedCacheIds": db.get_pinned_cached_track_ids(),
        "lyricsOffsets": lyrics_offsets,
    }))
    .into_response()
}

pub async fn music_saved_post(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(track) = val.get("track").and_then(|t| track_from_json(t, None)) else {
        return json_err(StatusCode::BAD_REQUEST, "Не удалось определить трек");
    };
    if id.is_empty() || track.id != id || track.title.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Не удалось определить трек");
    }
    match profile.db.set_saved_track(&track, true) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn music_saved_delete(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    if id.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Не удалось определить трек");
    }
    let t = Track {
        id,
        ..Default::default()
    };
    let _ = profile.db.set_saved_track(&t, false);
    Json(json!({ "ok": true })).into_response()
}

pub async fn music_favorites_post(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let val = match parse_json_body(&body, true) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(track) =
        resolve_track_record(&state, &profile.db, &id, val.get("track"), &params).await
    else {
        return json_err(StatusCode::NOT_FOUND, "Трек не найден");
    };
    let updated = profile.db.set_favorite(&track.id, true);
    maybe_schedule_sync(&state, mode);
    Json(updated).into_response()
}

pub async fn music_favorites_delete(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let updated = profile.db.set_favorite(&id, false);
    maybe_schedule_sync(&state, mode);
    match updated {
        Some(t) => Json(json!(t)).into_response(),
        None => Json(json!({ "ok": true, "id": id, "is_favorite": false })).into_response(),
    }
}

pub async fn music_playlists_get(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    Json(profile.db.get_playlists()).into_response()
}

pub async fn music_playlists_post(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let title = val.get("title").and_then(|v| v.as_str()).unwrap_or("");
    if title.trim().is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Укажите название плейлиста");
    }
    let desc = val
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let cover_url = val.get("cover_url").and_then(|v| v.as_str()).unwrap_or("");
    let tracks: Vec<Track> = val
        .get("tracks")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| track_from_json(x, None)).collect())
        .unwrap_or_default();
    let track_ids: Vec<String> = val
        .get("trackIds")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    match profile
        .db
        .create_playlist(None, title, desc, cover_url, &tracks, &track_ids)
    {
        Ok(pl) => {
            maybe_schedule_sync(&state, mode);
            (StatusCode::CREATED, Json(pl)).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn music_playlist_patch(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let updated = profile.db.update_playlist(
        &id,
        val.get("title").and_then(|v| v.as_str()),
        val.get("description").and_then(|v| v.as_str()),
        val.get("cover_url").and_then(|v| v.as_str()),
    );
    match updated {
        Some(pl) => {
            maybe_schedule_sync(&state, mode);
            Json(pl).into_response()
        }
        None => json_err(StatusCode::NOT_FOUND, "Плейлист не найден"),
    }
}

pub async fn music_playlist_delete(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    if !profile.db.delete_playlist(&id) {
        return json_err(StatusCode::NOT_FOUND, "Плейлист не найден");
    }
    maybe_schedule_sync(&state, mode);
    Json(json!({ "ok": true })).into_response()
}

pub async fn music_playlist_cover_get(
    Extension(state): Extension<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
) -> Response {
    let clean_name = name.split('?').next().unwrap_or(&name);
    if !PL_COVER_FILE_RE.is_match(clean_name) {
        return json_err(StatusCode::NOT_FOUND, "Обложка не найдена");
    }
    let path = state.downloads_dir.join("playlist-covers").join(clean_name);
    let Ok(meta) = fs::metadata(&path).await else {
        return json_err(StatusCode::NOT_FOUND, "Обложка не найдена");
    };
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let etag = format!("\"{}-{}\"", meta.len(), mtime_ms);
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str())
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, "public, max-age=3600")
            .body(Body::empty())
            .unwrap();
    }
    let Ok(bytes) = fs::read(&path).await else {
        return json_err(StatusCode::NOT_FOUND, "Обложка не найдена");
    };
    let mime = if clean_name.ends_with(".png") {
        "image/png"
    } else if clean_name.ends_with(".webp") {
        "image/webp"
    } else {
        "image/jpeg"
    };
    let b = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, "public, max-age=3600");
    if method == Method::HEAD {
        b.body(Body::empty()).unwrap()
    } else {
        b.body(Body::from(bytes)).unwrap()
    }
}

pub async fn music_playlist_order_put(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(arr) = val.get("trackIds").and_then(|v| v.as_array()) else {
        return json_err(StatusCode::BAD_REQUEST, "Ожидается массив trackIds");
    };
    let ids: Vec<String> = arr
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();
    match profile.db.reorder_playlist_tracks(&id, &ids) {
        Some(pl) => {
            maybe_schedule_sync(&state, mode);
            Json(pl).into_response()
        }
        None => json_err(StatusCode::NOT_FOUND, "Плейлист не найден"),
    }
}

pub async fn music_playlist_duplicate(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    match profile.db.duplicate_playlist(&id) {
        Ok(Some(pl)) => {
            maybe_schedule_sync(&state, mode);
            (StatusCode::CREATED, Json(pl)).into_response()
        }
        Ok(None) => json_err(StatusCode::NOT_FOUND, "Плейлист не найден"),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn music_playlist_cover_post(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    if !PL_ID_SAFE_RE.is_match(&id) {
        return json_err(StatusCode::BAD_REQUEST, "Некорректный ID плейлиста");
    }
    if body.len() > 3 * 1024 * 1024 {
        return json_err(StatusCode::PAYLOAD_TOO_LARGE, "Слишком большой запрос");
    }
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let data_url = val.get("dataUrl").and_then(|v| v.as_str()).unwrap_or("");
    let Some(caps) = DATA_URL_RE.captures(data_url) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "Поддерживаются изображения JPEG, PNG или WebP",
        );
    };
    let ext = if &caps[1] == "jpeg" || &caps[1] == "jpg" {
        "jpg"
    } else {
        &caps[1]
    };
    let Ok(buf) = base64::engine::general_purpose::STANDARD.decode(&caps[2]) else {
        return json_err(StatusCode::BAD_REQUEST, "Некорректные данные изображения");
    };
    if buf.is_empty() || buf.len() > 2 * 1024 * 1024 {
        return json_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Размер обложки не должен превышать 2 МБ",
        );
    }
    let covers_dir = state.downloads_dir.join("playlist-covers");
    let _ = fs::create_dir_all(&covers_dir).await;
    for other in ["jpg", "png", "webp"] {
        if other != ext {
            let _ = fs::remove_file(covers_dir.join(format!("{id}.{other}"))).await;
        }
    }
    let file_name = format!("{id}.{ext}");
    if fs::write(covers_dir.join(&file_name), buf).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Не удалось сохранить обложку");
    }
    let cover_url = format!("/api/music/playlist-cover/{file_name}?v={}", crate::utils::now_ms());
    match profile.db.update_playlist(&id, None, None, Some(&cover_url)) {
        Some(pl) => {
            maybe_schedule_sync(&state, mode);
            Json(pl).into_response()
        }
        None => json_err(StatusCode::NOT_FOUND, "Плейлист не найден"),
    }
}

pub async fn music_playlist_cover_delete(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    if !PL_ID_SAFE_RE.is_match(&id) {
        return json_err(StatusCode::BAD_REQUEST, "Некорректный ID плейлиста");
    }
    let covers_dir = state.downloads_dir.join("playlist-covers");
    for ext in ["jpg", "png", "webp"] {
        let _ = fs::remove_file(covers_dir.join(format!("{id}.{ext}"))).await;
    }
    match profile.db.update_playlist(&id, None, None, Some("")) {
        Some(pl) => {
            maybe_schedule_sync(&state, mode);
            Json(pl).into_response()
        }
        None => json_err(StatusCode::NOT_FOUND, "Плейлист не найден"),
    }
}

pub async fn music_playlist_tracks_post(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let track_obj = val.get("track").and_then(|t| track_from_json(t, None));
    let track_id = val.get("trackId").and_then(|v| v.as_str());
    if track_obj.is_none() && track_id.is_none() {
        return json_err(StatusCode::BAD_REQUEST, "Укажите трек для добавления");
    }
    match profile
        .db
        .add_track_to_playlist(&id, track_obj.as_ref(), track_id)
    {
        Ok(Some(pl)) => {
            maybe_schedule_sync(&state, mode);
            Json(pl).into_response()
        }
        Ok(None) => json_err(StatusCode::NOT_FOUND, "Плейлист не найден"),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn music_playlist_tracks_patch(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (Some(track_id), Some(target_id)) = (
        val.get("trackId").and_then(|v| v.as_str()),
        val.get("targetId").and_then(|v| v.as_str()),
    ) else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "Укажите трек и новое место в списке.",
        );
    };
    match profile.db.move_playlist_track(&id, track_id, target_id) {
        Some(pl) => {
            maybe_schedule_sync(&state, mode);
            Json(pl).into_response()
        }
        None => json_err(
            StatusCode::CONFLICT,
            "Состав плейлиста изменился. Повторите перемещение.",
        ),
    }
}

pub async fn music_playlist_track_delete(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath((playlist_id, track_id)): AxumPath<(String, String)>,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    match profile.db.remove_track_from_playlist(&playlist_id, &track_id) {
        Some(pl) => {
            maybe_schedule_sync(&state, mode);
            Json(pl).into_response()
        }
        None => json_err(StatusCode::NOT_FOUND, "Плейлист не найден"),
    }
}

pub async fn music_album_post(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id_str): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let Ok(album_id) = id_str.parse::<i64>() else {
        return json_err(StatusCode::BAD_REQUEST, "Некорректный ID альбома");
    };
    if album_id <= 0 {
        return json_err(StatusCode::BAD_REQUEST, "Некорректный ID альбома");
    }
    let val = match parse_json_body(&body, true) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut album_data = val.get("album").cloned();
    let mut tracks: Vec<Track> = val
        .get("tracks")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|t| track_from_json(t, None)).collect())
        .unwrap_or_default();

    if album_data.is_none() || tracks.is_empty() {
        if let Ok(fetched) = state.catalog.get_album(&album_id.to_string()).await {
            if album_data.is_none() {
                album_data = fetched.get("album").cloned();
            }
            if tracks.is_empty() {
                if let Some(arr) = fetched.get("tracks").and_then(|v| v.as_array()) {
                    tracks = arr.iter().filter_map(|t| track_from_json(t, None)).collect();
                }
            }
        }
    }

    let ad = album_data.as_ref();
    let title = ad
        .and_then(|a| a.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let artist = ad
        .and_then(|a| {
            a.pointer("/artist/name")
                .or_else(|| a.get("artist"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("");
    let artist_id = ad
        .and_then(|a| {
            a.get("artist_id")
                .or_else(|| a.pointer("/artist/id"))
                .and_then(|v| v.as_i64())
        })
        .unwrap_or(0);
    let cover_url = ad
        .and_then(|a| {
            a.get("cover_url")
                .or_else(|| a.get("cover_xl"))
                .or_else(|| a.get("cover_big"))
                .or_else(|| a.get("cover_medium"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("");
    let release_date = ad
        .and_then(|a| a.get("release_date"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    match profile
        .db
        .save_album(album_id, title, artist, artist_id, cover_url, release_date, None)
    {
        Ok(saved) => {
            if !tracks.is_empty() {
                profile.db.set_album_tracks(album_id, &tracks);
            }
            maybe_schedule_sync(&state, mode);
            Json(saved).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn music_album_delete(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let Ok(album_id) = id_str.parse::<i64>() else {
        return json_err(StatusCode::BAD_REQUEST, "Некорректный ID альбома");
    };
    if album_id <= 0 {
        return json_err(StatusCode::BAD_REQUEST, "Некорректный ID альбома");
    }
    profile.db.unsave_album(album_id);
    maybe_schedule_sync(&state, mode);
    Json(json!({ "ok": true })).into_response()
}

pub async fn music_artist_post(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id_str): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let Ok(artist_id) = id_str.parse::<i64>() else {
        return json_err(StatusCode::BAD_REQUEST, "Некорректный ID исполнителя");
    };
    if artist_id <= 0 {
        return json_err(StatusCode::BAD_REQUEST, "Некорректный ID исполнителя");
    }
    let val = match parse_json_body(&body, true) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let mut artist_data = val.get("artist").cloned();
    if artist_data.is_none() {
        if let Ok(fetched) = state.catalog.get_artist(&artist_id.to_string()).await {
            artist_data = fetched.get("artist").cloned();
        }
    }
    let ad = artist_data.as_ref();
    let name = ad
        .and_then(|a| a.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let pic = ad
        .and_then(|a| {
            a.get("picture_url")
                .or_else(|| a.get("picture_xl"))
                .or_else(|| a.get("picture_big"))
                .or_else(|| a.get("picture"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("");
    match profile.db.follow_artist(artist_id, name, pic, None) {
        Ok(f) => {
            maybe_schedule_sync(&state, mode);
            Json(f).into_response()
        }
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn music_artist_delete(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let Ok(artist_id) = id_str.parse::<i64>() else {
        return json_err(StatusCode::BAD_REQUEST, "Некорректный ID исполнителя");
    };
    if artist_id <= 0 {
        return json_err(StatusCode::BAD_REQUEST, "Некорректный ID исполнителя");
    }
    profile.db.unfollow_artist(artist_id);
    maybe_schedule_sync(&state, mode);
    Json(json!({ "ok": true })).into_response()
}

pub async fn music_history_post(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let track_obj = val.get("track").and_then(|t| track_from_json(t, None));
    let track_id = val.get("trackId").and_then(|v| v.as_str());
    if track_obj.is_none() && track_id.is_none() {
        return json_err(StatusCode::BAD_REQUEST, "Укажите трек");
    }
    let mut prefs=state.preferences.read().clone();
    if profile.db.music_prefs(&mut prefs,None).is_err() || prefs.get("history-paused-listener").is_some_and(|x|x=="true"){
        return Json(Value::Null).into_response()
    }
    let meta = PlayMeta {
        run_id: val.get("runId").and_then(Value::as_str).map(str::to_owned),
        duration_played_sec: val
            .get("durationPlayedSec")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        track_duration_sec: val
            .get("trackDurationSec")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        completion_ratio: val.get("completionRatio").and_then(|v| v.as_f64()),
        outcome: val
            .get("outcome")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        context: val
            .get("context")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        mood: val
            .get("mood")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        session_id: val
            .get("sessionId")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
    };
    let update_outcome = val
        .get("updateOutcome")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let res = if update_outcome {
        profile
            .db
            .record_play_outcome(track_obj.as_ref(), track_id, &meta)
    } else {
        profile.db.record_play(track_obj.as_ref(), track_id, &meta)
    };
    match res {
        Ok(recorded) => {state.firebase_sync.schedule_push();Json(recorded).into_response()},
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn music_history_delete(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    profile.db.clear_history();
    state.firebase_sync.schedule_push();
    Json(json!({ "ok": true })).into_response()
}

pub async fn music_dislikes_get(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    Json(profile.db.get_dislikes()).into_response()
}

pub async fn music_dislikes_post(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if val.get("kind").and_then(|v| v.as_str()) == Some("artist") {
        let aid = val
            .pointer("/artist/artist_id")
            .or_else(|| val.pointer("/artist/id"))
            .or_else(|| val.get("artistId"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if aid > 0 {
            let name = val
                .pointer("/artist/name")
                .or_else(|| val.pointer("/artist/artist"))
                .or_else(|| val.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if let Ok(item) = profile.db.dislike_artist(aid, name) {
                maybe_schedule_sync(&state, mode);
                return Json(item).into_response();
            }
        }
    }
    if let Some(tid) = val.pointer("/track/id").and_then(|v| v.as_str()) {
        if !tid.is_empty() {
            let title = val
                .pointer("/track/title")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let artist = val
                .pointer("/track/artist")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let aid = val
                .pointer("/track/artist_id")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if let Ok(item) = profile.db.dislike_track(tid, title, artist, aid) {
                maybe_schedule_sync(&state, mode);
                return Json(item).into_response();
            }
        }
    }
    json_err(StatusCode::BAD_REQUEST, "Укажите трек или исполнителя")
}

pub async fn music_dislikes_delete(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    AxumPath(item_key): AxumPath<String>,
) -> Response {
    let mode = pick_mode(&headers, &params);
    let profile = get_profile(&state, mode);
    profile.db.remove_dislike(&item_key);
    maybe_schedule_sync(&state, mode);
    Json(json!({ "ok": true })).into_response()
}

pub async fn music_search_history_delete(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    if let Some(q) = params.get("q") {
        profile.db.remove_search_history(q);
    } else {
        profile.db.clear_search_history();
    }
    Json(json!({ "ok": true })).into_response()
}

pub async fn music_cache_get(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    Json(profile.resolver.cache_stats()).into_response()
}

pub async fn music_cache_clear(
    Extension(state): Extension<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profile = get_profile(&state, pick_mode(&headers, &params));
    let (ok, cleared) = profile.resolver.clear_cache().await;
    Json(json!({ "ok": ok, "cleared": cleared })).into_response()
}

fn cover_cache_key(url: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    // Deterministic 128-bit FNV-1a-like hex key using two salted hashers (no extra crates needed)
    let mut h1 = DefaultHasher::new();
    "yoump3-cover-v1".hash(&mut h1);
    url.hash(&mut h1);
    let mut h2 = DefaultHasher::new();
    url.len().hash(&mut h2);
    url.as_bytes().iter().rev().for_each(|b| b.hash(&mut h2));
    format!("{:016x}{:016x}", h1.finish(), h2.finish())
}

fn cover_response(
    method: &Method,
    ct: &str,
    bytes: axum::body::Bytes,
    etag: &str,
) -> Response {
    let builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, ct)
        .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
        .header(header::ETAG, etag)
        .header(header::CONTENT_LENGTH, bytes.len().to_string());
    if *method == Method::HEAD {
        builder.body(Body::empty()).unwrap()
    } else {
        builder.body(Body::from(bytes)).unwrap()
    }
}

pub async fn music_cover_proxy(
    Extension(state): Extension<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = params.get("url").map(|s| s.as_str()).unwrap_or("");
    if !is_allowed_cover_url(target) {
        return json_err(StatusCode::BAD_REQUEST, "Недопустимый URL обложки");
    }

    let key = cover_cache_key(target);
    let etag = format!("\"{key}\"");
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == etag)
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
            .header(header::ETAG, etag)
            .body(Body::empty())
            .unwrap();
    }

    // 1. In-memory cache hit (<0.1ms)
    if let Some(entry) = state.cover_cache.get(&key) {
        let (ct, bytes) = entry.value();
        return cover_response(&method, ct, bytes.clone(), &etag);
    }

    // 2. Local disk cache hit (<1ms)
    let cache_dir = state.downloads_dir.join("cover-cache");
    let bin_path = cache_dir.join(format!("{key}.bin"));
    let meta_path = cache_dir.join(format!("{key}.ct"));
    if let Ok(raw) = tokio::fs::read(&bin_path).await {
        if !raw.is_empty() && raw.len() <= 8 * 1024 * 1024 {
            let ct = tokio::fs::read_to_string(&meta_path)
                .await
                .unwrap_or_else(|_| "image/jpeg".to_string());
            let ct = ct.trim().to_string();
            let ct = if ct.starts_with("image/") {
                ct
            } else {
                "image/jpeg".to_string()
            };
            let bytes = axum::body::Bytes::from(raw);
            if state.cover_cache.len() > 240 {
                state.cover_cache.clear();
            }
            state
                .cover_cache
                .insert(key.clone(), (ct.clone(), bytes.clone()));
            return cover_response(&method, &ct, bytes, &etag);
        }
    }

    // 3. Upstream fetch via HTTP/2 pooled client
    let Ok(upstream) = state
        .http_client
        .get(target)
        .timeout(std::time::Duration::from_secs(8))
        .send()
        .await
    else {
        return json_err(StatusCode::BAD_GATEWAY, "Не удалось загрузить обложку");
    };
    if !is_allowed_cover_url(upstream.url().as_str()) {
        return json_err(StatusCode::FORBIDDEN, "Недопустимый редирект обложки");
    }
    if !upstream.status().is_success() {
        let code = if upstream.status().as_u16() == 404 {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::BAD_GATEWAY
        };
        return json_err(code, "Не удалось загрузить обложку");
    }
    let ct = upstream
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/jpeg")
        .to_string();
    if !ct.to_lowercase().starts_with("image/") {
        return json_err(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Ответ не является изображением",
        );
    }
    if method == Method::HEAD {
        let mut builder = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, ct)
            .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
            .header(header::ETAG, etag);
        if let Some(cl) = upstream.headers().get("content-length") {
            if let Ok(v) = cl.to_str() {
                builder = builder.header(header::CONTENT_LENGTH, v);
            }
        }
        return builder.body(Body::empty()).unwrap();
    }
    let Ok(bytes) = upstream.bytes().await else {
        return json_err(StatusCode::BAD_GATEWAY, "Не удалось загрузить обложку");
    };
    if !bytes.is_empty() && bytes.len() <= 8 * 1024 * 1024 {
        if state.cover_cache.len() > 240 {
            state.cover_cache.clear();
        }
        state
            .cover_cache
            .insert(key.clone(), (ct.clone(), bytes.clone()));
        let bytes_disk = bytes.clone();
        let ct_disk = ct.clone();
        tokio::spawn(async move {
            let _ = tokio::fs::create_dir_all(&cache_dir).await;
            let _ = tokio::fs::write(&meta_path, ct_disk.as_bytes()).await;
            let _ = tokio::fs::write(&bin_path, &bytes_disk).await;
        });
    }
    cover_response(&method, &ct, bytes, &etag)
}

pub async fn music_import_external_parse(
    Extension(state): Extension<Arc<AppState>>,
    body: axum::body::Bytes,
) -> Response {
    let val = match parse_json_body(&body, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let url = val.get("url").and_then(|v| v.as_str());
    let text = val.get("text").and_then(|v| v.as_str());
    match import_external::parse_external_import(&state.http_client, url, text).await {
        Ok(res) => Json(res).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}
