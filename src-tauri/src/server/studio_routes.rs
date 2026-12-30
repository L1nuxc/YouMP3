use crate::models::{Job, Preferences};
use crate::services::jobs::{
    parse_duration_from_probe, probe_audio_ffmpeg, pump_jobs, terminate_pid,
};
use crate::storage::{atomic_json, clean_storage, storage_report, valid_preferences};
use crate::utils::media::range_header;
use crate::utils::now_ms;
use crate::AppState;
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query};
use axum::Extension;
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

static TAG_TITLE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?im)^\s*title\s*:\s*(.+)$").unwrap());
static TAG_ARTIST_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?im)^\s*artist\s*:\s*(.+)$").unwrap());
static TAG_ALBUM_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?im)^\s*album\s*:\s*(.+)$").unwrap());

fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn job_scope<'a>(_headers: &'a HeaderMap, _params: &'a HashMap<String, String>) -> Option<&'static str> {
    Some("listener")
}

fn parse_obj(bytes: &[u8]) -> Result<Value, Response> {
    let v: Value = serde_json::from_slice(bytes)
        .map_err(|_| json_err(StatusCode::BAD_REQUEST, "Ожидается объект JSON"))?;
    if !v.is_object() {
        return Err(json_err(StatusCode::BAD_REQUEST, "Ожидается объект JSON"));
    }
    Ok(v)
}

pub async fn get_health(Extension(state): Extension<Arc<AppState>>) -> impl IntoResponse {
    Json(state.get_health().await)
}

pub async fn get_preferences(Extension(state): Extension<Arc<AppState>>) -> impl IntoResponse {
    let mut prefs = state.preferences.read().clone();
    let _ = state.listener.db.music_prefs(&mut prefs,None);
    Json(prefs)
}

pub async fn post_preferences(
    Extension(state): Extension<Arc<AppState>>,
    body: axum::body::Bytes,
) -> Response {
    if body.len() > 2 * 1024 * 1024 {
        return json_err(StatusCode::PAYLOAD_TOO_LARGE, "Слишком большой запрос");
    }
    let Ok(mut prefs) = serde_json::from_slice::<Preferences>(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "Некорректные настройки интерфейса");
    };
    if !valid_preferences(&prefs) {
        return json_err(StatusCode::BAD_REQUEST, "Некорректные настройки интерфейса");
    }
    match state.listener.db.music_prefs(&mut prefs,Some(&state.preferences.read())) {
        Ok(true) => state.firebase_sync.schedule_push(),
        Ok(false) => (),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR,"Не удалось сохранить настройки"),
    }
    *state.preferences.write() = prefs.clone();
    let _ = atomic_json(&state.downloads_dir.join("preferences.json"), &prefs).await;
    Json(json!({ "ok": true })).into_response()
}

pub async fn get_settings(Extension(state): Extension<Arc<AppState>>) -> impl IntoResponse {
    Json(state.settings.read().clone())
}

pub async fn post_settings(
    Extension(state): Extension<Arc<AppState>>,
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
    Extension(state): Extension<Arc<AppState>>,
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
    Extension(state): Extension<Arc<AppState>>,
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
    Extension(state): Extension<Arc<AppState>>,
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

pub async fn post_job_action(
    Extension(state): Extension<Arc<AppState>>,
    AxumPath((action, id)): AxumPath<(String, String)>,
    body: axum::body::Bytes,
) -> Response {
    if !matches!(action.as_str(), "cancel" | "edit") {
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
    json_err(StatusCode::NOT_FOUND, "Не найдено")
}

pub async fn post_import(
    Extension(state): Extension<Arc<AppState>>,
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

    let scope = job_scope(&headers, &params).unwrap_or("listener");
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

pub async fn get_jobs(
    Extension(state): Extension<Arc<AppState>>,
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

pub async fn get_media(
    Extension(state): Extension<Arc<AppState>>,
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

