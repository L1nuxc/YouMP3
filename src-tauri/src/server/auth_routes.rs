use crate::AppState;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::sync::Arc;

pub async fn get_auth_state(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.firebase_sync.get_state())
}

pub async fn get_web_config(State(state): State<Arc<AppState>>) -> Response {
    match state.firebase_sync.get_web_config() {
        Some(cfg) => (StatusCode::OK, Json(json!(cfg))).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Firebase ещё не настроен" })),
        )
            .into_response(),
    }
}

pub async fn post_auth_config(
    State(state): State<Arc<AppState>>,
    body: axum::body::Bytes,
) -> Response {
    let Ok(val) = serde_json::from_slice::<Value>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Ожидается объект JSON" })),
        )
            .into_response();
    };
    if !val.is_object() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Ожидается объект JSON" })),
        )
            .into_response();
    }
    let cfg_input = val.get("config").unwrap_or(&val);
    match state.firebase_sync.save_config(cfg_input) {
        Ok(st) => (StatusCode::OK, Json(json!(st))).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub async fn post_google_start(State(state): State<Arc<AppState>>) -> Response {
    if !state.firebase_sync.get_state().configured {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Сначала подключите firebaseConfig" })),
        )
            .into_response();
    }
    let nonce = state.firebase_sync.create_auth_state();
    let port = state.port.load(std::sync::atomic::Ordering::SeqCst);
    let url = format!(
        "http://localhost:{port}/auth-google.html?state={}",
        urlencoding::encode(&nonce)
    );
    (StatusCode::OK, Json(json!({ "authUrl": url }))).into_response()
}

pub async fn post_google_callback(
    State(state): State<Arc<AppState>>,
    body: axum::body::Bytes,
) -> Response {
    let Ok(val) = serde_json::from_slice::<Value>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Ожидается объект JSON" })),
        )
            .into_response();
    };
    match state.firebase_sync.complete_google_login(&val).await {
        Ok(st) => (StatusCode::OK, Json(json!(st))).into_response(),
        Err((code, msg)) => (
            StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
            Json(json!({ "error": msg })),
        )
            .into_response(),
    }
}

pub async fn post_sync(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.firebase_sync.sync_now().await)
}

pub async fn post_logout(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.firebase_sync.logout())
}
