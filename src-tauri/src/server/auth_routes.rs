use crate::AppState;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde_json::{json, Value};
use std::sync::Arc;

pub async fn get_auth_state(Extension(state): Extension<Arc<AppState>>) -> impl IntoResponse {
    Json(state.firebase_sync.get_state())
}

pub async fn get_web_config(Extension(state): Extension<Arc<AppState>>) -> Response {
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
    State(root): State<Arc<AppState>>,
    Extension(state): Extension<Arc<AppState>>,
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
    let _guard = root.profile_switch.lock().await;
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

pub async fn post_google_start(Extension(state): Extension<Arc<AppState>>) -> Response {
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
    State(root): State<Arc<AppState>>,
    Extension(state): Extension<Arc<AppState>>,
    body: axum::body::Bytes,
) -> Response {
    let Ok(val) = serde_json::from_slice::<Value>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Ожидается объект JSON" })),
        )
            .into_response();
    };
    let _guard = root.profile_switch.lock().await;
    match state.firebase_sync.verify_google_login(&val).await {
        Ok(session) => switch(&root, &state, Some(session)).await,
        Err((code, msg)) => (
            StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
            Json(json!({ "error": msg })),
        )
            .into_response(),
    }
}

pub async fn queue(Extension(state): Extension<Arc<AppState>>,body:axum::body::Bytes)->Response{
    if !state.firebase_sync.get_state().signed_in{return StatusCode::UNAUTHORIZED.into_response()}
    let data=if body.is_empty(){None}else{
        let Ok(value)=serde_json::from_slice::<Value>(&body) else{return StatusCode::BAD_REQUEST.into_response()};
        Some(value)
    };
    match state.listener.db.resume_queue(data.as_ref()){
        Ok(value)=>{if data.is_some(){state.firebase_sync.schedule_push();}Json(value).into_response()},
        Err(_)=>(StatusCode::BAD_REQUEST,Json(json!({"error":"Для переноса выберите очередь без локальных файлов."}))).into_response()
    }
}

pub async fn post_sync(Extension(state): Extension<Arc<AppState>>) -> impl IntoResponse {
    Json(state.firebase_sync.sync_now().await)
}

pub async fn post_logout(State(root): State<Arc<AppState>>, Extension(state): Extension<Arc<AppState>>) -> Response {
    let _guard = root.profile_switch.lock().await;
    switch(&root, &state, None).await
}

async fn switch(root: &Arc<AppState>, previous: &Arc<AppState>,
    session: Option<crate::services::firebase_sync::FirebaseSession>) -> Response {
    match root.switch_profile(previous, session).await {
        Ok(next) => Json(next.firebase_sync.get_state()).into_response(),
        Err(_) => (StatusCode::CONFLICT, Json(json!({
            "error": "Не удалось открыть библиотеку. Проверьте доступ к папке профиля и повторите вход."
        }))).into_response(),
    }
}
