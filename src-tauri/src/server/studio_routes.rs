use crate::models::{Job, Preferences, TrimRange};
use crate::services::analyzer::probe_duration_native;
use crate::services::jobs::{
    compute_waveform, export_job_file, parse_duration_from_probe, probe_audio_ffmpeg, pump_jobs,
    run_command_capture, start_analysis, terminate_pid,
};
use crate::services::search::{run_ytdlp_description, run_ytdlp_search, search_options};
use crate::storage::{atomic_json, clean_storage, storage_report, valid_preferences};
use crate::utils::edits::correction;
use crate::utils::media::{range_header, safe_name};
use crate::utils::now_ms;
use crate::utils::options::{encode_args, validate};
use crate::{AppState, SearchTaskState};
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::StreamExt;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

static YT_VID_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[\w-]{11}$").unwrap());
static TAG_TITLE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?im)^\s*title\s*:\s*(.+)$").unwrap());
static TAG_ARTIST_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?im)^\s*artist\s*:\s*(.+)$").unwrap());
static TAG_ALBUM_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?im)^\s*album\s*:\s*(.+)$").unwrap());

fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn job_scope<'a>(headers: &'a HeaderMap, params: &'a HashMap<String, String>) -> Option<&'static str> {
    let raw = headers
        .get("x-yoump3-mode")
        .and_then(|v| v.to_str().ok())
        .or_else(|| params.get("mode").map(|s| s.as_str()));
    match raw {
        Some("listener") => Some("listener"),
        Some("studio") => Some("studio"),
        _ => None,
    }
}

fn parse_obj(bytes: &[u8]) -> Result<Value, Response> {
    let v: Value = serde_json::from_slice(bytes)
        .map_err(|_| json_err(StatusCode::BAD_REQUEST, "Ожидается объект JSON"))?;
    if !v.is_object() {
        return Err(json_err(StatusCode::BAD_REQUEST, "Ожидается объект JSON"));
    }
    Ok(v)
}

pub async fn get_health(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.get_health().await)
}

pub async fn get_preferences(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let prefs = state.preferences.read().clone();
    Json(prefs)
}

pub async fn post_preferences(
    State(state): State<Arc<AppState>>,
    body: axum::body::Bytes,
) -> Response {
    if body.len() > 2 * 1024 * 1024 {
        return json_err(StatusCode::PAYLOAD_TOO_LARGE, "Слишком большой запрос");
    }
    let Ok(prefs) = serde_json::from_slice::<Preferences>(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "Некорректные настройки интерфейса");
    };
    if !valid_preferences(&prefs) {
        return json_err(StatusCode::BAD_REQUEST, "Некорректные настройки интерфейса");
    }
    *state.preferences.write() = prefs.clone();
    let _ = atomic_json(&state.downloads_dir.join("preferences.json"), &prefs).await;
    Json(json!({ "ok": true })).into_response()
}

pub async fn get_settings(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.settings.read().clone())
}

pub async fn post_settings(
    State(state): State<Arc<AppState>>,
    body: axum::body::Bytes,
) -> Response {
    let val = match parse_obj(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let updated = {
        let mut s = state.settings.write();
        if let Some(m) = val.get("metadata").and_then(|v| v.as_bool()) {
            s.metadata = m;
        }
        if let Some(c) = val.get("cover").and_then(|v| v.as_bool()) {
            s.cover = c;
        }
        if let Some(p) = val.get("proxy").and_then(|v| v.as_str()) {
            let trimmed = p.trim();
            if trimmed.is_empty() {
                s.proxy = None;
            } else if trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
                || trimmed.starts_with("socks5://")
                || trimmed.starts_with("socks5h://")
            {
                s.proxy = Some(trimmed.chars().take(256).collect());
            }
        }
        s.clone()
    };
    let _ = atomic_json(&state.downloads_dir.join("settings.json"), &updated).await;
    Json(updated).into_response()
}

pub async fn get_storage(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let scope = job_scope(&headers, &params);
    let mut scoped: Vec<Job> = state
        .jobs
        .read()
        .values()
        .filter(|j| scope.map(|s| state.job_mode(j) == s).unwrap_or(true))
        .cloned()
        .collect();
    let report = storage_report(&state.downloads_dir, &mut scoped).await;
    {
        let mut map = state.jobs.write();
        for j in scoped {
            if let Some(orig) = map.get_mut(&j.id) {
                orig.missing = j.missing;
            }
        }
    }
    state.invalidate_jobs_cache();
    let warnings = state.warnings.lock().clone();
    Json(json!({
        "bytes": report.bytes,
        "unused": report.unused,
        "missing": report.missing,
        "deleted": report.deleted,
        "warnings": warnings,
    }))
    .into_response()
}

pub async fn post_storage_clean(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let val = match parse_obj(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if state.is_busy() {
        return json_err(StatusCode::CONFLICT, "Дождитесь завершения задач.");
    }
    let purge = val.get("purge").and_then(|v| v.as_bool()).unwrap_or(false);
    let scope = job_scope(&headers, &params);
    let _maint = state.maintenance_lock.lock().await;
    state.in_maintenance.store(true, Ordering::SeqCst);

    let mut snapshot: Vec<Job> = state
        .jobs
        .read()
        .values()
        .filter(|j| scope.map(|s| state.job_mode(j) == s).unwrap_or(true))
        .cloned()
        .collect();
    let purge_ids: Vec<String> = if purge {
        snapshot
            .iter()
            .filter(|j| j.deleted_at.is_some())
            .map(|j| j.id.clone())
            .collect()
    } else {
        vec![]
    };
    let clean_res = clean_storage(&state.downloads_dir, &mut snapshot, purge).await;
    if clean_res.is_ok() {
        let mut map = state.jobs.write();
        for j in snapshot {
            if let Some(orig) = map.get_mut(&j.id) {
                orig.pending_cover = j.pending_cover;
            }
        }
        for id in purge_ids {
            map.remove(&id);
            state.waves.remove(&id);
        }
    }
    let _ = state.persist_jobs().await;
    state.in_maintenance.store(false, Ordering::SeqCst);

    match clean_res {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn post_library_action(
    State(state): State<Arc<AppState>>,
    AxumPath((action, id)): AxumPath<(String, String)>,
) -> Response {
    if !matches!(action.as_str(), "trash" | "restore" | "retry") {
        return json_err(StatusCode::NOT_FOUND, "Не найдено");
    }
    {
        let mut map = state.jobs.write();
        let Some(j) = map.get_mut(&id) else {
            return json_err(StatusCode::NOT_FOUND, "Трек не найден.");
        };
        if j.editing.unwrap_or(false)
            || j.analysis_status.as_deref() == Some("running")
            || !matches!(j.status.as_str(), "done" | "error" | "canceled")
        {
            return json_err(StatusCode::CONFLICT, "Дождитесь завершения операции.");
        }
        match action.as_str() {
            "trash" => j.deleted_at = Some(now_ms()),
            "restore" => j.deleted_at = None,
            "retry" => {
                if (j.url.is_none() && j.kind.as_deref() != Some("trim"))
                    || j.deleted_at.is_some()
                    || !matches!(j.status.as_str(), "error" | "canceled")
                {
                    return json_err(
                        StatusCode::BAD_REQUEST,
                        "Повтор доступен для неудачной загрузки.",
                    );
                }
                j.status = "queued".into();
                j.progress = 0.0;
                j.error = None;
            }
            _ => {}
        }
    }
    let _ = state.persist_jobs().await;
    pump_jobs(Arc::clone(&state));
    Json(json!({ "ok": true })).into_response()
}

pub async fn post_correct(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let val = match parse_obj(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    {
        let mut map = state.jobs.write();
        let Some(j) = map.get_mut(&id) else {
            return json_err(StatusCode::NOT_FOUND, "Готовый трек не найден.");
        };
        if j.status != "done" || j.deleted_at.is_some() {
            return json_err(StatusCode::NOT_FOUND, "Готовый трек не найден.");
        }
        if j.editing.unwrap_or(false) || j.analysis_status.as_deref() == Some("running") {
            return json_err(StatusCode::CONFLICT, "Дождитесь завершения текущей операции.");
        }
        if val.get("reset").and_then(|v| v.as_bool()).unwrap_or(false) {
            j.manual_analysis = None;
        } else {
            match correction(&val) {
                Ok(c) => j.manual_analysis = serde_json::to_value(c).ok(),
                Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
            }
        }
    }
    let _ = state.persist_jobs().await;
    Json(json!({ "ok": true })).into_response()
}

pub async fn post_art(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    if body.len() > 5 * 1024 * 1024 {
        return json_err(StatusCode::PAYLOAD_TOO_LARGE, "Обложка до 5 МБ.");
    }
    {
        let mut map = state.jobs.write();
        let Some(j) = map.get_mut(&id) else {
            return json_err(StatusCode::NOT_FOUND, "Готовый трек не найден.");
        };
        if j.status != "done" || j.deleted_at.is_some() {
            return json_err(StatusCode::NOT_FOUND, "Готовый трек не найден.");
        }
        if j.editing.unwrap_or(false) || j.analysis_status.as_deref() == Some("running") {
            return json_err(StatusCode::CONFLICT, "Дождитесь завершения текущей операции.");
        }
        j.editing = Some(true);
    }
    state.invalidate_jobs_cache();

    let dir = state.downloads_dir.join(&id);
    let temp = dir.join("custom-image");
    let res = async {
        fs::write(&temp, &body).await?;
        let args = vec![
            "-nostdin".into(),
            "-v".into(),
            "error".into(),
            "-y".into(),
            "-protocol_whitelist".into(),
            "file,pipe".into(),
            "-i".into(),
            temp.to_string_lossy().to_string(),
            "-frames:v".into(),
            "1".into(),
            "-vf".into(),
            "scale=800:800:force_original_aspect_ratio=decrease".into(),
            dir.join("pending-cover.jpg").to_string_lossy().to_string(),
        ];
        run_command_capture(&state.ffmpeg, &args, 60, None, Some(&state), |_| {}).await?;
        Ok::<(), anyhow::Error>(())
    }
    .await;

    let _ = fs::remove_file(&temp).await;
    {
        let mut map = state.jobs.write();
        if let Some(j) = map.get_mut(&id) {
            j.editing = Some(false);
            if res.is_ok() {
                j.pending_cover = Some(true);
            }
        }
    }
    state.invalidate_jobs_cache();

    match res {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(_) => json_err(
            StatusCode::BAD_REQUEST,
            "Не удалось прочитать изображение.",
        ),
    }
}

pub async fn post_metadata(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    let val = match parse_obj(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let title: String = val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(200)
        .collect();
    if title.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "Укажите название.");
    }
    let artist: String = val
        .get("artist")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(160)
        .collect();
    let album: String = val
        .get("album")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(200)
        .collect();
    let remove_cover = val
        .get("removeCover")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let use_pending_req = val
        .get("usePendingCover")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let job_snap = {
        let mut map = state.jobs.write();
        let Some(j) = map.get_mut(&id) else {
            return json_err(StatusCode::NOT_FOUND, "Готовый трек не найден.");
        };
        if j.status != "done" || j.deleted_at.is_some() {
            return json_err(StatusCode::NOT_FOUND, "Готовый трек не найден.");
        }
        if j.editing.unwrap_or(false) || j.analysis_status.as_deref() == Some("running") {
            return json_err(StatusCode::CONFLICT, "Дождитесь завершения текущей операции.");
        }
        j.editing = Some(true);
        j.clone()
    };
    state.invalidate_jobs_cache();

    let dir = state.downloads_dir.join(&id);
    let use_pending = job_snap.pending_cover.unwrap_or(false) && use_pending_req;
    let cover_name = if remove_cover {
        None
    } else if use_pending {
        Some("pending-cover.jpg")
    } else if job_snap.cover.unwrap_or(false) {
        Some("cover.jpg")
    } else {
        None
    };

    let prev_file = job_snap.file.clone().unwrap_or_default();
    let new_file = format!("edited-{}.{}", Uuid::new_v4(), job_snap.format);
    let mut enc_job = job_snap.clone();
    enc_job.title = title.clone();
    enc_job.track = Some(title.clone());
    enc_job.artist = Some(artist.clone());
    enc_job.album = Some(album.clone());
    enc_job.trim = None;
    let mut s = enc_job.settings.unwrap_or_default();
    s.metadata = true;
    s.cover = cover_name.is_some();
    enc_job.settings = Some(s);
    if enc_job.quality.is_none() {
        enc_job.quality = Some(
            if matches!(enc_job.format.as_str(), "wav" | "flac") {
                "16"
            } else {
                "192"
            }
            .to_string(),
        );
    }

    let cover_path = cover_name.map(|c| dir.join(c));
    let args = encode_args(
        &enc_job,
        cover_path.as_deref(),
        &dir.join(&prev_file),
        &dir.join(&new_file),
    );

    let res = run_command_capture(&state.ffmpeg, &args, 1800, None, Some(&state), |_| {}).await;
    match res {
        Ok(_) => {
            if cover_name == Some("pending-cover.jpg") {
                let _ = fs::copy(dir.join("pending-cover.jpg"), dir.join("cover.jpg")).await;
            } else if remove_cover {
                let _ = fs::remove_file(dir.join("cover.jpg")).await;
            }
            let new_size = fs::metadata(dir.join(&new_file))
                .await
                .map(|m| m.len())
                .ok();
            let mut updated_job = {
                let mut map = state.jobs.write();
                if let Some(j) = map.get_mut(&id) {
                    j.title = title.clone();
                    j.track = Some(title);
                    j.artist = Some(artist);
                    j.album = Some(album);
                    j.file = Some(new_file);
                    j.cover = Some(cover_name.is_some());
                    j.pending_cover = Some(false);
                    j.modified = Some(now_ms());
                    j.size = new_size;
                    j.editing = Some(false);
                    Some(j.clone())
                } else {
                    None
                }
            };
            if let Some(ref mut uj) = updated_job {
                export_job_file(&state, uj).await;
                state.jobs.write().insert(uj.id.clone(), uj.clone());
            }
            let _ = state.persist_jobs().await;
            let _ = fs::remove_file(dir.join(&prev_file)).await;
            let _ = fs::remove_file(dir.join("pending-cover.jpg")).await;
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => {
            if let Some(j) = state.jobs.write().get_mut(&id) {
                j.editing = Some(false);
            }
            state.invalidate_jobs_cache();
            json_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        }
    }
}

pub async fn get_wave(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let job_opt = state.jobs.read().get(&id).cloned();
    let Some(job) = job_opt else {
        return json_err(StatusCode::NOT_FOUND, "Аудио недоступно.");
    };
    if job.status != "done" || job.deleted_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, "Аудио недоступно.");
    }
    if job.editing.unwrap_or(false) {
        return json_err(StatusCode::CONFLICT, "Дождитесь завершения текущей операции.");
    }

    let need_start = match state.waves.get(&id) {
        None => true,
        Some(v) => v.get("status").and_then(|s| s.as_str()) == Some("error"),
    };
    if need_start {
        if state.waves.len() >= 60 {
            let to_rm = state
                .waves
                .iter()
                .find(|e| e.value().get("status").and_then(|s| s.as_str()) != Some("running"))
                .map(|e| e.key().clone());
            if let Some(k) = to_rm {
                state.waves.remove(&k);
            }
        }
        state.waves.insert(id.clone(), json!({ "status": "running" }));
        let st = Arc::clone(&state);
        let jid = id.clone();
        let file = job.file.clone().unwrap_or_default();
        let mut dur = job.duration.unwrap_or(0.0);
        tokio::spawn(async move {
            let cache_path = st.downloads_dir.join(&jid).join("wave.json");
            if let Ok(txt) = fs::read_to_string(&cache_path).await {
                if let Ok(mut data) = serde_json::from_str::<Value>(&txt) {
                    if let Some(obj) = data.as_object_mut() {
                        obj.insert("status".into(), json!("done"));
                    }
                    st.waves.insert(jid, data);
                    return;
                }
            }
            let audio_path = st.downloads_dir.join(&jid).join(&file);
            if dur <= 0.0 {
                let native_dur = {
                    let p = audio_path.clone();
                    tokio::task::spawn_blocking(move || probe_duration_native(&p))
                        .await
                        .ok()
                        .flatten()
                };
                if let Some(parsed) = native_dur {
                    dur = parsed;
                    if let Some(j) = st.jobs.write().get_mut(&jid) {
                        j.duration = Some(dur);
                    }
                    let _ = st.persist_jobs().await;
                } else {
                    let probe = probe_audio_ffmpeg(&st.ffmpeg, &audio_path).await;
                    if let Some(parsed) = parse_duration_from_probe(&probe) {
                        dur = parsed;
                        if let Some(j) = st.jobs.write().get_mut(&jid) {
                            j.duration = Some(dur);
                        }
                        let _ = st.persist_jobs().await;
                    } else {
                        st.waves.insert(
                            jid,
                            json!({ "status": "error", "error": "Не удалось определить длительность." }),
                        );
                        return;
                    }
                }
            }
            match compute_waveform(&st.ffmpeg, &audio_path, dur).await {
                Ok(mut data) => {
                    let _ = fs::write(&cache_path, serde_json::to_string(&data).unwrap_or_default()).await;
                    if let Some(obj) = data.as_object_mut() {
                        obj.insert("status".into(), json!("done"));
                    }
                    st.waves.insert(jid, data);
                }
                Err(e) => {
                    st.waves
                        .insert(jid, json!({ "status": "error", "error": e.to_string() }));
                }
            }
        });
    }

    let val = state
        .waves
        .get(&id)
        .map(|v| v.clone())
        .unwrap_or_else(|| json!({ "status": "running" }));
    Json(val).into_response()
}

pub async fn get_description(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !YT_VID_RE.is_match(&id) {
        return json_err(StatusCode::NOT_FOUND, "Не найдено");
    }
    let need_start = match state.descriptions.get(&id) {
        None => true,
        Some(v) => v.get("status").and_then(|s| s.as_str()) == Some("error"),
    };
    if need_start {
        let running = state
            .descriptions
            .iter()
            .filter(|e| e.value().get("status").and_then(|s| s.as_str()) == Some("running"))
            .count();
        if running >= 2 {
            return json_err(StatusCode::TOO_MANY_REQUESTS, "Дождитесь загрузки описания.");
        }
        state
            .descriptions
            .insert(id.clone(), json!({ "status": "running" }));
        let st = Arc::clone(&state);
        let vid = id.clone();
        tokio::spawn(async move {
            match run_ytdlp_description(&st.ytdlp, &vid).await {
                Ok(desc) => {
                    st.descriptions
                        .insert(vid, json!({ "status": "done", "description": desc }));
                }
                Err(e) => {
                    st.descriptions
                        .insert(vid, json!({ "status": "error", "error": e.to_string() }));
                }
            }
        });
    }
    let val = state
        .descriptions
        .get(&id)
        .map(|v| v.clone())
        .unwrap_or_else(|| json!({ "status": "running" }));
    Json(val).into_response()
}

pub async fn post_search(
    State(state): State<Arc<AppState>>,
    body: axum::body::Bytes,
) -> Response {
    let val = match parse_obj(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let opts = match search_options(&val) {
        Ok(o) => o,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, e.to_string()),
    };

    let now = now_ms();
    let stale: Vec<String> = state
        .searches
        .iter()
        .filter(|e| now - e.value().created > 300_000)
        .map(|e| e.key().clone())
        .collect();
    for k in stale {
        state.searches.remove(&k);
    }

    let key = serde_json::to_string(&opts).unwrap_or_default();
    if let Some(cached) = state
        .searches
        .iter()
        .find(|e| e.value().key == key && e.value().status == "done")
    {
        return Json(json!({ "id": cached.value().id })).into_response();
    }

    let running = state
        .searches
        .iter()
        .filter(|e| e.value().status == "running")
        .count();
    if running >= 2 {
        return json_err(
            StatusCode::TOO_MANY_REQUESTS,
            "Дождитесь завершения поиска или отмените его.",
        );
    }

    let id = Uuid::new_v4().to_string();
    state.searches.insert(
        id.clone(),
        SearchTaskState {
            id: id.clone(),
            key,
            status: "running".into(),
            created: now,
            items: vec![],
            error: None,
        },
    );

    let st = Arc::clone(&state);
    let sid = id.clone();
    tokio::spawn(async move {
        match run_ytdlp_search(&st.ytdlp, &opts, st.search_plugins_dir.as_ref()).await {
            Ok(items) => {
                if let Some(mut s) = st.searches.get_mut(&sid) {
                    if s.status == "running" {
                        s.items = items;
                        s.status = "done".into();
                    }
                }
            }
            Err(e) => {
                if let Some(mut s) = st.searches.get_mut(&sid) {
                    if s.status == "running" {
                        s.status = "error".into();
                        s.error = Some(e.to_string());
                    }
                }
            }
        }
    });

    (StatusCode::ACCEPTED, Json(json!({ "id": id }))).into_response()
}

pub async fn get_search(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let Some(s) = state.searches.get(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Поиск устарел. Повторите запрос.");
    };
    let mut out = json!({
        "id": s.id,
        "status": s.status,
        "created": s.created,
        "items": s.items,
    });
    if let Some(ref e) = s.error {
        out.as_object_mut().unwrap().insert("error".into(), json!(e));
    }
    Json(out).into_response()
}

pub async fn delete_search(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let Some(mut s) = state.searches.get_mut(&id) else {
        return json_err(StatusCode::NOT_FOUND, "Поиск устарел. Повторите запрос.");
    };
    if s.status == "running" {
        s.status = "canceled".into();
    }
    Json(json!({ "ok": true })).into_response()
}

pub async fn post_job_action(
    State(state): State<Arc<AppState>>,
    AxumPath((action, id)): AxumPath<(String, String)>,
    body: axum::body::Bytes,
) -> Response {
    if !matches!(action.as_str(), "cancel" | "edit" | "trim") {
        return json_err(StatusCode::NOT_FOUND, "Не найдено");
    }
    if action == "cancel" {
        {
            let mut map = state.jobs.write();
            let Some(j) = map.get_mut(&id) else {
                return json_err(StatusCode::NOT_FOUND, "Трек не найден");
            };
            if matches!(j.status.as_str(), "done" | "error" | "canceled") {
                return json_err(StatusCode::CONFLICT, "Задача уже завершена");
            }
            j.status = "canceled".into();
        }
        if let Some((_, pid)) = state.job_pids.remove(&id) {
            terminate_pid(pid);
        }
        let _ = state.persist_jobs().await;
        return Json(json!({ "ok": true })).into_response();
    }

    let val = match parse_obj(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };

    if action == "edit" {
        {
            let mut map = state.jobs.write();
            let Some(j) = map.get_mut(&id) else {
                return json_err(StatusCode::NOT_FOUND, "Трек не найден");
            };
            if let Some(fav) = val.get("favorite").and_then(|v| v.as_bool()) {
                j.favorite = Some(fav);
            }
            if let Some(arr) = val.get("tags").and_then(|v| v.as_array()) {
                let mut seen = HashSet::new();
                let mut tags = Vec::new();
                for t in arr {
                    if let Some(s) = t.as_str() {
                        let clean: String = s.trim().chars().take(32).collect();
                        if !clean.is_empty() && seen.insert(clean.clone()) {
                            tags.push(clean);
                            if tags.len() >= 15 {
                                break;
                            }
                        }
                    }
                }
                j.tags = Some(tags);
            }
        }
        let _ = state.persist_jobs().await;
        return Json(json!({ "ok": true })).into_response();
    }

    // trim
    let start = val.get("start").and_then(|v| v.as_f64()).unwrap_or(f64::NAN);
    let end = val.get("end").and_then(|v| v.as_f64()).unwrap_or(f64::NAN);
    let new_job = {
        let map = state.jobs.read();
        let Some(j) = map.get(&id) else {
            return json_err(StatusCode::NOT_FOUND, "Трек не найден");
        };
        if j.status != "done"
            || j.deleted_at.is_some()
            || j.editing.unwrap_or(false)
            || !start.is_finite()
            || !end.is_finite()
            || start < 0.0
            || end <= start
            || end - start > 21600.0
            || j.duration.map(|d| end > d + 0.1).unwrap_or(false)
        {
            return json_err(
                StatusCode::BAD_REQUEST,
                "Укажите корректное начало и конец фрагмента.",
            );
        }
        let half = (end - start) / 2.0;
        let fade_in = val
            .get("fadeIn")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            .clamp(0.0, half.min(10.0));
        let fade_out = val
            .get("fadeOut")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            .clamp(0.0, half.min(10.0));
        let fmt = if j.format == "ogg" {
            "mp3".to_string()
        } else {
            j.format.clone()
        };
        let qual = j.quality.clone().unwrap_or_else(|| {
            if matches!(j.format.as_str(), "wav" | "flac") {
                "16".into()
            } else {
                "192".into()
            }
        });
        Job {
            id: Uuid::new_v4().to_string(),
            library_mode: Some(state.job_mode(j).to_string()),
            parent_id: Some(j.id.clone()),
            kind: Some("trim".into()),
            trim: Some(TrimRange { start, end }),
            fade_in: Some(fade_in),
            fade_out: Some(fade_out),
            title: format!("{} (фрагмент)", j.title),
            artist: j.artist.clone(),
            track: Some(format!(
                "{} (фрагмент)",
                j.track.as_deref().unwrap_or(&j.title)
            )),
            album: j.album.clone(),
            format: fmt,
            quality: Some(qual),
            status: "queued".into(),
            created: now_ms(),
            progress: 0.0,
            service: j.service.clone(),
            tags: j.tags.clone().or_else(|| Some(vec![])),
            settings: Some(state.settings.read().clone()),
            duration: Some(end - start),
            ..Default::default()
        }
    };
    let jid = new_job.id.clone();
    state.jobs.write().insert(jid.clone(), new_job);
    let _ = state.persist_jobs().await;
    pump_jobs(Arc::clone(&state));
    (StatusCode::ACCEPTED, Json(json!({ "id": jid }))).into_response()
}

pub async fn post_import(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    let name = params
        .get("name")
        .map(|s| s.as_str())
        .unwrap_or("audio.mp3");
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    if !matches!(ext.as_str(), "mp3" | "wav" | "flac" | "m4a" | "opus" | "ogg") {
        return json_err(
            StatusCode::BAD_REQUEST,
            "Поддерживаются MP3, WAV, FLAC, M4A, Opus и OGG.",
        );
    }

    let id = Uuid::new_v4().to_string();
    let dir = state.downloads_dir.join(&id);
    if fs::create_dir_all(&dir).await.is_err() {
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Не удалось сохранить файл при импорте.",
        );
    }
    let file_name = format!("audio.{ext}");
    let file_path = dir.join(&file_name);

    let mut size = 0u64;
    let write_res: Result<(), (StatusCode, String)> = async {
        let mut f = File::create(&file_path)
            .await
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Не удалось сохранить файл при импорте.".into()))?;
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk
                .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Не удалось сохранить файл при импорте.".into()))?;
            size += chunk.len() as u64;
            if size > 200 * 1024 * 1024 {
                return Err((StatusCode::PAYLOAD_TOO_LARGE, "Лимит импорта — 200 МБ.".into()));
            }
            f.write_all(&chunk)
                .await
                .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Не удалось сохранить файл при импорте.".into()))?;
        }
        f.flush()
            .await
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Не удалось сохранить файл при импорте.".into()))?;
        Ok(())
    }
    .await;

    if let Err((st, msg)) = write_res {
        let _ = fs::remove_dir_all(&dir).await;
        return json_err(st, msg);
    }
    if size == 0 {
        let _ = fs::remove_dir_all(&dir).await;
        return json_err(StatusCode::BAD_REQUEST, "Файл пуст.");
    }

    let probe = probe_audio_ffmpeg(&state.ffmpeg, &file_path).await;
    let seconds = parse_duration_from_probe(&probe);
    if seconds.is_none() || !probe.to_lowercase().contains("audio:") {
        let _ = fs::remove_dir_all(&dir).await;
        return json_err(StatusCode::BAD_REQUEST, "Не удалось прочитать аудиофайл.");
    }

    let tag_title = TAG_TITLE_RE
        .captures(&probe)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string());
    let tag_artist = TAG_ARTIST_RE
        .captures(&probe)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
        .unwrap_or_default();
    let tag_album = TAG_ALBUM_RE
        .captures(&probe)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
        .unwrap_or_default();
    let stem = std::path::Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let title: String = tag_title
        .filter(|s| !s.is_empty())
        .or_else(|| if stem.is_empty() { None } else { Some(stem) })
        .unwrap_or_else(|| "Без названия".into())
        .chars()
        .take(200)
        .collect();

    let scope = job_scope(&headers, &params).unwrap_or("studio");
    let job = Job {
        id: id.clone(),
        title: title.clone(),
        track: Some(title),
        artist: Some(tag_artist.chars().take(160).collect()),
        album: Some(tag_album.chars().take(200).collect()),
        duration: seconds,
        library_mode: Some(scope.to_string()),
        service: "import".into(),
        format: ext,
        file: Some(file_name),
        status: "done".into(),
        progress: 100.0,
        size: Some(size),
        created: now_ms(),
        ..Default::default()
    };
    state.jobs.write().insert(id.clone(), job);
    let _ = state.persist_jobs().await;
    (StatusCode::CREATED, Json(json!({ "id": id }))).into_response()
}

pub async fn post_analyze(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let job_opt = state.jobs.read().get(&id).cloned();
    let Some(job) = job_opt else {
        return json_err(StatusCode::NOT_FOUND, "Готовый файл не найден.");
    };
    if job.status != "done" || job.deleted_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, "Готовый файл не найден.");
    }
    if state.analyzing.load(Ordering::SeqCst) || job.editing.unwrap_or(false) {
        return json_err(StatusCode::CONFLICT, "Дождитесь завершения анализа.");
    }
    start_analysis(Arc::clone(&state), id);
    (StatusCode::ACCEPTED, Json(json!({ "ok": true }))).into_response()
}

pub async fn get_jobs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let scope = job_scope(&headers, &params);
    let trash = params.contains_key("trash");
    let compact = params.contains_key("compact");
    let cache_key: u8 = match scope {
        Some("listener") => 4,
        Some("studio") => 8,
        _ => 0,
    } | if trash { 2 } else { 0 }
        | if compact { 1 } else { 0 };

    let (text, etag) = if let Some(entry) = state.jobs_cache.get(&cache_key) {
        entry.clone()
    } else {
        let mut list: Vec<Value> = state
            .jobs
            .read()
            .values()
            .filter(|j| {
                scope.map(|s| state.job_mode(j) == s).unwrap_or(true)
                    && if trash {
                        j.deleted_at.is_some()
                    } else {
                        j.deleted_at.is_none()
                    }
            })
            .filter_map(|j| {
                let mut v = serde_json::to_value(j).ok()?;
                if let Some(obj) = v.as_object_mut() {
                    obj.remove("file");
                    if compact {
                        obj.remove("description");
                    }
                }
                Some(v)
            })
            .collect();
        list.sort_by_key(|v| v.get("created").and_then(|c| c.as_i64()).unwrap_or(0));
        let txt = serde_json::to_string(&list).unwrap_or_else(|_| "[]".into());
        let hash = hex::encode(Sha256::digest(txt.as_bytes()));
        let tag = format!("\"{hash}\"");
        state.jobs_cache.insert(cache_key, (txt.clone(), tag.clone()));
        (txt, tag)
    };

    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str())
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .body(Body::empty())
            .unwrap();
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::ETAG, etag)
        .body(Body::from(text))
        .unwrap()
}

pub async fn post_jobs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !ct.starts_with("application/json") {
        return json_err(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Ожидается JSON");
    }
    if body.len() > 4096 {
        return json_err(StatusCode::PAYLOAD_TOO_LARGE, "Слишком большой запрос");
    }
    let val = match parse_obj(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let raw_url = val.get("url").and_then(|v| v.as_str()).unwrap_or("");
    let req_srv = val.get("service").and_then(|v| v.as_str());
    let fmt = val.get("format").and_then(|v| v.as_str()).unwrap_or("");
    let qual = val
        .get("quality")
        .and_then(|v| {
            v.as_str()
                .map(|s| s.to_string())
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        })
        .unwrap_or_default();
    let opts = match validate(raw_url, req_srv, fmt, &qual) {
        Ok(o) => o,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };
    let scope = job_scope(&headers, &params).unwrap_or("studio");
    let force = val.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
    let dup_id = state
        .jobs
        .read()
        .values()
        .find(|j| {
            state.job_mode(j) == scope
                && j.url.as_deref() == Some(opts.url.as_str())
                && j.deleted_at.is_none()
                && !matches!(j.status.as_str(), "error" | "canceled")
        })
        .map(|j| j.id.clone());
    if let Some(did) = dup_id {
        if !force {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "Эта ссылка уже в библиотеке или очереди.",
                    "duplicateId": did
                })),
            )
                .into_response();
        }
    }

    let id = Uuid::new_v4().to_string();
    let job = Job {
        id: id.clone(),
        url: Some(opts.url),
        service: opts.service,
        format: opts.format,
        quality: Some(opts.quality),
        library_mode: Some(scope.to_string()),
        title: "Ожидает загрузки".into(),
        status: "queued".into(),
        progress: 0.0,
        created: now_ms(),
        force: Some(force),
        settings: Some(state.settings.read().clone()),
        ..Default::default()
    };
    state.jobs.write().insert(id.clone(), job);
    let _ = state.persist_jobs().await;
    pump_jobs(Arc::clone(&state));
    (StatusCode::ACCEPTED, Json(json!({ "id": id }))).into_response()
}

pub async fn get_media(
    State(state): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    AxumPath((kind, id)): AxumPath<(String, String)>,
) -> Response {
    if !matches!(kind.as_str(), "stream" | "cover") {
        return json_err(StatusCode::NOT_FOUND, "Не найдено");
    }
    let cover = kind == "cover";
    let job_opt = state.jobs.read().get(&id).cloned();
    let Some(job) = job_opt else {
        return json_err(StatusCode::NOT_FOUND, "Файл недоступен");
    };
    if job.deleted_at.is_some() || job.status != "done" {
        return json_err(StatusCode::NOT_FOUND, "Файл недоступен");
    }
    if cover && !job.cover.unwrap_or(false) {
        return json_err(StatusCode::NOT_FOUND, "Нет обложки");
    }
    let file_name = if cover {
        "cover.jpg"
    } else {
        job.file.as_deref().unwrap_or("")
    };
    let file_path = state.downloads_dir.join(&job.id).join(file_name);
    let meta = match fs::metadata(&file_path).await {
        Ok(m) => m,
        Err(_) => {
            if !cover && !job.missing.unwrap_or(false) {
                if let Some(j) = state.jobs.write().get_mut(&id) {
                    j.missing = Some(true);
                }
                state.invalidate_jobs_cache();
            }
            return json_err(StatusCode::NOT_FOUND, "Файл отсутствует на диске.");
        }
    };
    if !cover && job.missing.unwrap_or(false) {
        if let Some(j) = state.jobs.write().get_mut(&id) {
            j.missing = Some(false);
        }
        state.invalidate_jobs_cache();
    }

    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut etag_opt = None;
    if cover {
        let etag = format!("\"{size}-{mtime_ms}\"");
        if headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            == Some(etag.as_str())
        {
            return Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .header(header::ETAG, etag)
                .header(header::CACHE_CONTROL, "private, max-age=300")
                .body(Body::empty())
                .unwrap();
        }
        etag_opt = Some(etag);
    }

    let range = if let Some(rh) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        match range_header(rh, size) {
            Some(r) => Some(r),
            None => {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                    .body(Body::empty())
                    .unwrap();
            }
        }
    } else {
        None
    };

    let mime = if cover {
        "image/jpeg"
    } else {
        match job.format.as_str() {
            "mp3" => "audio/mpeg",
            "wav" => "audio/wav",
            "m4a" => "audio/mp4",
            "flac" => "audio/flac",
            "opus" | "ogg" => "audio/ogg",
            _ => "application/octet-stream",
        }
    };
    let (status, len, start) = match range {
        Some(r) => (StatusCode::PARTIAL_CONTENT, r.end - r.start + 1, r.start),
        None => (StatusCode::OK, size, 0),
    };
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, len.to_string());
    if let Some(etag) = etag_opt {
        builder = builder
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, "private, max-age=300");
    }
    if let Some(r) = range {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{size}", r.start, r.end),
        );
    }
    if method == Method::HEAD {
        return builder.body(Body::empty()).unwrap();
    }
    let Ok(mut f) = File::open(&file_path).await else {
        return json_err(StatusCode::NOT_FOUND, "Файл отсутствует на диске.");
    };
    if start > 0 && f.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "Ошибка чтения файла.");
    }
    let stream = ReaderStream::new(f.take(len));
    builder.body(Body::from_stream(stream)).unwrap()
}

pub async fn get_file_download(
    State(state): State<Arc<AppState>>,
    method: Method,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let job_opt = state.jobs.read().get(&id).cloned();
    let Some(job) = job_opt else {
        return json_err(StatusCode::NOT_FOUND, "Файл не найден");
    };
    if job.deleted_at.is_some() || job.status != "done" {
        return json_err(StatusCode::NOT_FOUND, "Файл не найден");
    }
    let file_path = state
        .downloads_dir
        .join(&job.id)
        .join(job.file.as_deref().unwrap_or(""));
    let Ok(meta) = fs::metadata(&file_path).await else {
        return json_err(
            StatusCode::NOT_FOUND,
            "Файл отсутствует на диске. Восстановите копию или загрузите снова.",
        );
    };
    let display = match job.artist.as_deref().filter(|s| !s.is_empty()) {
        Some(art) => format!("{art} — {}", job.track.as_deref().unwrap_or(&job.title)),
        None => job.title.clone(),
    };
    let name = safe_name(&display, &job.format);
    let encoded = urlencoding::encode(&name);
    let disp = format!(
        "attachment; filename=\"audio.{}\"; filename*=UTF-8''{encoded}",
        job.format
    );
    let builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, meta.len().to_string())
        .header(header::CONTENT_DISPOSITION, disp);
    if method == Method::HEAD {
        return builder.body(Body::empty()).unwrap();
    }
    let Ok(f) = File::open(&file_path).await else {
        return json_err(StatusCode::NOT_FOUND, "Файл не найден");
    };
    builder.body(Body::from_stream(ReaderStream::new(f))).unwrap()
}
