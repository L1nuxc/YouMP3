pub mod auth_routes;
pub mod music_routes;
pub mod studio_routes;

use crate::AppState;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::fs;
use tokio::net::TcpListener;

static LOCAL_HOST_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^(127\.0\.0\.1|localhost):\d+$").unwrap());

const CSP_MAIN: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https:; media-src 'self' blob:; connect-src 'self' ipc: http://ipc.localhost https://ipc.localhost; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
const CSP_AUTH: &str = "default-src 'self'; script-src 'self' 'unsafe-inline' https://www.gstatic.com https://apis.google.com https://*.firebaseapp.com https://accounts.google.com; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https://*.googleusercontent.com; frame-src 'self' https://*.firebaseapp.com https://accounts.google.com; connect-src 'self' ipc: http://ipc.localhost https://ipc.localhost https://*.googleapis.com https://*.firebaseapp.com https://www.gstatic.com; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

async fn security_middleware(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !LOCAL_HOST_RE.is_match(host) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Только локальное подключение" })),
        )
            .into_response();
    }
    if let Some(origin) = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if origin != format!("http://{host}") {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "Недопустимый источник" })),
            )
                .into_response();
        }
    }

    let path = req.uri().path().to_string();
    let method = req.method().clone();
    let active = state.active();
    if req.headers().get("x-yoump3-profile").is_some_and(|epoch|
        epoch.as_bytes() != active.profile_epoch.as_bytes()) {
        return (StatusCode::CONFLICT, [("x-yoump3-profile-changed", "1")],
            Json(json!({"error":"Аккаунт изменился"}))).into_response();
    }
    req.extensions_mut().insert(active.clone());
    if active.in_maintenance.load(Ordering::SeqCst)
        && method == Method::POST
        && !path.starts_with("/api/auth/")
        && !path.starts_with("/api/desktop/")
    {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "Дождитесь завершения резервного копирования." })),
        )
            .into_response();
    }

    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    if path.starts_with("/api/") {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
        headers.insert("x-yoump3-profile", HeaderValue::from_str(&active.profile_epoch).unwrap());
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    if !path.starts_with("/api/auth/") {
        let csp = if path == "/auth-google.html" {
            CSP_AUTH
        } else {
            CSP_MAIN
        };
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(csp),
        );
    }
    resp
}

fn asset_relative_path(url_path: &str) -> Option<&'static str> {
    match url_path {
        "/" => Some("public/index.html"),
        "/preferences.js" => Some("public/preferences.js"),
        "/release-notes.js" => Some("public/release-notes.js"),
        "/workspace.js" => Some("public/workspace.js"),
        "/workspace.css" => Some("public/workspace.css"),
        "/studio-redesign.css" => Some("public/studio-redesign.css"),
        "/ym-player.css" => Some("public/ym-player.css"),
        "/music-platform.css" => Some("public/music-platform.css"),
        "/listener-design.css" => Some("public/listener-design.css"),
        "/ym-wave.css" => Some("public/ym-wave.css"),
        "/design-v2.css" => Some("public/design-v2.css"),
        "/ym-wave.js" => Some("public/ym-wave.js"),
        "/artist-picker.js" => Some("public/artist-picker.js"),
        "/external-import.js" => Some("public/external-import.js"),
        "/hotkeys.js" => Some("public/hotkeys.js"),
        "/notifications.js" => Some("public/notifications.js"),
        "/ym-springs.js" => Some("public/ym-springs.js"),
        "/ym-tab-pill.js" => Some("public/ym-tab-pill.js"),
        "/ym-jelly-slider.js" => Some("public/ym-jelly-slider.js"),
        "/ym-spring-controls.js" => Some("public/ym-spring-controls.js"),
        "/ym-palette.js" => Some("public/ym-palette.js"),
        "/ym-lyrics.js" => Some("public/ym-lyrics.js"),
        "/ym-player-motion.js" => Some("public/ym-player-motion.js"),
        "/ym-cover-parallax.js" => Some("public/ym-cover-parallax.js"),
        "/ym-cover-ripple.js" => Some("public/ym-cover-ripple.js"),
        "/quick-search.js" => Some("public/quick-search.js"),
        "/account-widget.js" => Some("public/account-widget.js"),
        "/auth-google.html" => Some("public/auth-google.html"),
        "/ym-player-range.js" => Some("public/ym-player-range.js"),
        "/ym-player-engine.js" => Some("public/ym-player-engine.js"),
        "/ym-player-ui.js" => Some("public/ym-player-ui.js"),
        "/window-controls.js" => Some("public/window-controls.js"),
        "/ym-sidebar.js" => Some("public/ym-sidebar.js"),
        "/artist-search.js" => Some("public/artist-search.js"),
        "/cover-viewer.js" => Some("public/cover-viewer.js"),
        "/playback-session.js" => Some("public/playback-session.js"),
        "/music-views.js" => Some("public/music-views.js"),
        "/motion.js" => Some("public/motion.js"),
        "/icons.js" => Some("public/icons.js"),
        "/lucide.svg" => Some("public/lucide.svg"),
        "/check.svg" => Some("public/check.svg"),
        "/logo.svg" => Some("public/logo.svg"),
        "/style.css" => Some("public/style.css"),
        "/app.js" => Some("public/app.js"),
        _ => None,
    }
}

async fn serve_static_asset(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let path = req.uri().path();
    let Some(rel) = asset_relative_path(path) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Не найдено" })),
        )
            .into_response();
    };
    let method = req.method().clone();
    if method != Method::GET && method != Method::HEAD {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({ "error": "Метод не поддерживается" })),
        )
            .into_response();
    }
    let full = state.root_dir.join(rel);
    let Ok(meta) = fs::metadata(&full).await else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Не найдено" })),
        )
            .into_response();
    };
    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let etag = format!("\"{size}-{mtime_ms}\"");

    let ct = if rel.ends_with(".svg") {
        "image/svg+xml"
    } else if rel.ends_with(".css") {
        "text/css"
    } else if rel.ends_with(".js") || rel.ends_with(".mjs") {
        "text/javascript"
    } else {
        "text/html; charset=utf-8"
    };
    let cc = if rel.ends_with(".svg") {
        "public, max-age=86400"
    } else {
        "no-cache"
    };

    if req
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str())
    {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, cc)
            .body(Body::empty())
            .unwrap();
    }

    let Ok(bytes) = fs::read(&full).await else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Ошибка чтения ресурса" })),
        )
            .into_response();
    };

    let builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, ct)
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, cc);
    if method == Method::HEAD {
        builder.body(Body::empty()).unwrap()
    } else {
        builder.body(Body::from(bytes)).unwrap()
    }
}

pub fn build_router(state: Arc<AppState>) -> Router {
    router_with_routes(state, Router::new())
}

fn router_with_routes(state: Arc<AppState>, routes: Router<Arc<AppState>>) -> Router {
    Router::new()
        // Auth / Firebase sync routes
        .route("/api/auth/state", get(auth_routes::get_auth_state))
        .route("/api/auth/web-config", get(auth_routes::get_web_config))
        .route("/api/auth/config", post(auth_routes::post_auth_config))
        .route("/api/auth/google/start", post(auth_routes::post_google_start))
        .route(
            "/api/auth/google/callback",
            post(auth_routes::post_google_callback),
        )
        .route("/api/auth/queue", post(auth_routes::queue))
        .route("/api/auth/sync", post(auth_routes::post_sync))
        .route("/api/auth/logout", post(auth_routes::post_logout))
        // Catalog routes
        .route("/api/catalog/search", get(music_routes::catalog_search))
        .route("/api/catalog/charts", get(music_routes::catalog_charts))
        .route("/api/catalog/home", get(music_routes::catalog_home))
        .route("/api/catalog/mix", get(music_routes::catalog_mix))
        .route("/api/catalog/wave", get(music_routes::catalog_wave))
        .route(
            "/api/catalog/artist-suggestions",
            get(music_routes::catalog_artist_suggestions),
        )
        .route(
            "/api/catalog/artist/{id}/related",
            get(music_routes::catalog_artist_related),
        )
        .route(
            "/api/catalog/artist/{id}/tracks",
            get(music_routes::catalog_artist_tracks),
        )
        .route(
            "/api/catalog/artist/{id}/supplements",
            get(music_routes::catalog_artist_supplements),
        )
        .route(
            "/api/catalog/playlist/{id}",
            get(music_routes::catalog_playlist),
        )
        .route("/api/catalog/artist/{id}", get(music_routes::catalog_artist))
        .route("/api/catalog/album/{id}", get(music_routes::catalog_album))
        .route("/api/catalog/track/{id}", get(music_routes::catalog_track))
        // Music library / playback routes
        .route("/api/music/prepare", post(music_routes::music_prepare))
        .route(
            "/api/music/stream/{id}",
            get(music_routes::music_stream).head(music_routes::music_stream),
        )
        .route(
            "/api/music/sources/{id}",
            get(music_routes::music_sources_get).post(music_routes::music_sources_post),
        )
        .route(
            "/api/music/download/{id}",
            post(music_routes::music_download),
        )
        .route(
            "/api/music/lyrics/{id}",
            get(music_routes::music_lyrics_get).patch(music_routes::music_lyrics_patch),
        )
        .route(
            "/api/music/genius/{id}",
            get(music_routes::music_genius_get).post(music_routes::music_genius_post),
        )
        .route("/api/music/library", get(music_routes::music_library))
        .route(
            "/api/music/saved/{id}",
            post(music_routes::music_saved_post).delete(music_routes::music_saved_delete),
        )
        .route(
            "/api/music/favorites/{id}",
            post(music_routes::music_favorites_post).delete(music_routes::music_favorites_delete),
        )
        .route(
            "/api/music/playlists",
            get(music_routes::music_playlists_get).post(music_routes::music_playlists_post),
        )
        .route(
            "/api/music/playlists/{id}",
            patch(music_routes::music_playlist_patch).delete(music_routes::music_playlist_delete),
        )
        .route(
            "/api/music/playlist-cover/{name}",
            get(music_routes::music_playlist_cover_get)
                .head(music_routes::music_playlist_cover_get),
        )
        .route(
            "/api/music/playlists/{id}/tracks/order",
            put(music_routes::music_playlist_order_put),
        )
        .route(
            "/api/music/playlists/{id}/duplicate",
            post(music_routes::music_playlist_duplicate),
        )
        .route(
            "/api/music/playlists/{id}/cover",
            post(music_routes::music_playlist_cover_post)
                .delete(music_routes::music_playlist_cover_delete),
        )
        .route(
            "/api/music/playlists/{id}/tracks",
            post(music_routes::music_playlist_tracks_post)
                .patch(music_routes::music_playlist_tracks_patch),
        )
        .route(
            "/api/music/playlists/{id}/tracks/{track_id}",
            delete(music_routes::music_playlist_track_delete),
        )
        .route(
            "/api/music/albums/{id}",
            post(music_routes::music_album_post).delete(music_routes::music_album_delete),
        )
        .route(
            "/api/music/artists/{id}",
            post(music_routes::music_artist_post).delete(music_routes::music_artist_delete),
        )
        .route(
            "/api/music/taste-artists",
            get(music_routes::music_taste_artists_get).put(music_routes::music_taste_artists_put),
        )
        .route(
            "/api/music/history",
            post(music_routes::music_history_post).delete(music_routes::music_history_delete),
        )
        .route(
            "/api/music/dislikes",
            get(music_routes::music_dislikes_get).post(music_routes::music_dislikes_post),
        )
        .route(
            "/api/music/dislikes/{key}",
            delete(music_routes::music_dislikes_delete),
        )
        .route(
            "/api/music/search-history",
            delete(music_routes::music_search_history_delete),
        )
        .route("/api/music/cache", get(music_routes::music_cache_get))
        .route(
            "/api/music/cache/clear",
            post(music_routes::music_cache_clear),
        )
        .route(
            "/api/music/cover-proxy",
            get(music_routes::music_cover_proxy).head(music_routes::music_cover_proxy),
        )
        .route(
            "/api/music/import-external/parse",
            post(music_routes::music_import_external_parse),
        )
        .route(
            "/api/music/migration/dry-run",
            get(music_routes::music_migration_dry_run),
        )
        .route(
            "/api/music/migration/apply",
            post(music_routes::music_migration_apply),
        )
        .route(
            "/api/music/migration/rollback",
            post(music_routes::music_migration_rollback),
        )
        // Studio & system routes
        .route("/api/health", get(studio_routes::get_health))
        .route(
            "/api/preferences",
            get(studio_routes::get_preferences).post(studio_routes::post_preferences),
        )
        .route(
            "/api/settings",
            get(studio_routes::get_settings).post(studio_routes::post_settings),
        )
        .route("/api/storage", get(studio_routes::get_storage))
        .route("/api/storage/clean", post(studio_routes::post_storage_clean))
        .route("/api/jobs", get(studio_routes::get_jobs))
        .route(
            "/api/import",
            post(studio_routes::post_import).layer(DefaultBodyLimit::max(210 * 1024 * 1024)),
        )
        // Parameterized action & media routes
        .route("/api/trash/{id}", post(|s, AxumPath(id)| studio_routes::post_library_action(s, AxumPath(("trash".into(), id)))))
        .route("/api/restore/{id}", post(|s, AxumPath(id)| studio_routes::post_library_action(s, AxumPath(("restore".into(), id)))))
        .route("/api/retry/{id}", post(|s, AxumPath(id)| studio_routes::post_library_action(s, AxumPath(("retry".into(), id)))))
        .route("/api/cancel/{id}", post(|s, AxumPath(id), b| studio_routes::post_job_action(s, AxumPath(("cancel".into(), id)), b)))
        .route("/api/edit/{id}", post(|s, AxumPath(id), b| studio_routes::post_job_action(s, AxumPath(("edit".into(), id)), b)))
        .route(
            "/api/stream/{id}",
            get(|s, m, h, AxumPath(id)| studio_routes::get_media(s, m, h, AxumPath(("stream".into(), id))))
                .head(|s, m, h, AxumPath(id)| studio_routes::get_media(s, m, h, AxumPath(("stream".into(), id)))),
        )
        .route(
            "/api/cover/{id}",
            get(|s, m, h, AxumPath(id)| studio_routes::get_media(s, m, h, AxumPath(("cover".into(), id))))
                .head(|s, m, h, AxumPath(id)| studio_routes::get_media(s, m, h, AxumPath(("cover".into(), id)))),
        )
        .merge(routes)
        .fallback(serve_static_asset)
        .layer(DefaultBodyLimit::max(6 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security_middleware,
        ))
        .with_state(state)
}

pub async fn start_http_server(
    state: Arc<AppState>,
    requested_port: u16,
) -> anyhow::Result<(u16, tokio::task::JoinHandle<()>)> {
    start_server_with_routes(state, requested_port, Router::new()).await
}

pub async fn start_server_with_routes(
    state: Arc<AppState>,
    requested_port: u16,
    routes: Router<Arc<AppState>>,
) -> anyhow::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind(("127.0.0.1", requested_port)).await?;
    let port = listener.local_addr()?.port();
    state.port.store(port, Ordering::SeqCst);
    let router = router_with_routes(state, routes);

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok((port, handle))
}
