use super::*;
use axum::{
    extract::State as AxumState, http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response, sse::{Event, KeepAlive, Sse}},
    routing::post, Json, Router,
};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use std::convert::Infallible;

#[derive(Clone)]
pub struct Bridge {
    token: uuid::Uuid,
    events: broadcast::Sender<String>,
}

impl Bridge {
    pub fn new() -> Self {
        Self { token: uuid::Uuid::new_v4(), events: broadcast::channel(128).0 }
    }

    pub fn script(&self, origin: &str) -> String {
        BRIDGE_JS.replace("__DESKTOP_ORIGIN__", origin)
            .replace("__DESKTOP_TOKEN__", &self.token.to_string())
    }

    pub fn send(&self, name: &str, data: impl serde::Serialize) -> bool {
        self.events.send(json!([name, data]).to_string()).is_ok()
    }

    fn authorized(&self, headers: &HeaderMap) -> bool {
        headers.get("x-yoump3-desktop-token").and_then(|v| v.to_str().ok())
            .is_some_and(|s| s == self.token.to_string())
    }

    pub fn routes(&self, app: AppHandle) -> Router<Arc<AppState>> {
        Router::new()
            .route("/api/desktop/invoke", post(invoke))
            .route("/api/desktop/events", post(events))
            .with_state((self.clone(), app))
    }
}

async fn events(AxumState((bridge, _)): AxumState<(Bridge, AppHandle)>, headers: HeaderMap) -> Response {
    if !bridge.authorized(&headers) { return StatusCode::FORBIDDEN.into_response(); }
    let stream = futures_util::stream::unfold(bridge.events.subscribe(), |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(data) => return Some((Ok::<_, Infallible>(Event::default().data(data)), rx)),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default()).into_response()
}

#[derive(Deserialize)]
struct Message {
    cmd: String,
    #[serde(default)]
    args: Value,
}

async fn invoke(AxumState((bridge, app)): AxumState<(Bridge, AppHandle)>, headers: HeaderMap,
    Json(message): Json<Message>) -> Response {
    if !bridge.authorized(&headers) { return StatusCode::FORBIDDEN.into_response(); }
    match dispatch(&app, message).await {
        Ok(value) => Json(value).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))).into_response(),
    }
}

fn arg<T: serde::de::DeserializeOwned>(args: &Value, key: &str) -> Result<T,String> {
    serde_json::from_value(args[key].clone()).map_err(|_| format!("Invalid argument: {key}"))
}

// Both transports share the exact same command handlers, including their origin checks.
async fn dispatch(app: &AppHandle, Message { cmd, args }: Message) -> Result<Value, String> {
    let state = app.try_state::<Arc<DesktopState>>().ok_or("Desktop not ready")?;
    let win = app.get_webview_window("main").ok_or("Window unavailable")?;
    let response = match cmd.as_str() {
        "reveal_main_window" => json!(reveal_main_window(app.clone(), win, state).await?),
        "confirm_exit_flush" => json!(confirm_exit_flush(state).await?),
        "window_start_dragging" => json!(window_start_dragging(win, state).await?),
        "window_set_zoom" => json!(window_set_zoom(win, state, arg(&args, "factor")?).await?),
        "window_control" => json!(window_control(win, state, arg(&args, "action")?).await?),
        "window_hide_to_tray" => json!(window_hide_to_tray(app.clone(), win, state, arg(&args, "unloadWebview")?).await?),
        "window_set_minimize_to_tray" => json!(window_set_minimize_to_tray(win, state, arg(&args, "enabled")?).await?),
        "native_audio_capabilities" => json!(native_audio_capabilities(win, state).await?),
        "native_audio_play" => json!(native_audio_play(win, state, arg(&args, "req")?).await?),
        "native_audio_preload" => json!(native_audio_preload(win, state, arg(&args, "req")?).await?),
        "native_audio_crossfade" => json!(native_audio_crossfade(win, state, arg(&args, "durationSec")?, arg(&args, "trackId")?).await?),
        "native_audio_pause" => json!(native_audio_pause(win, state).await?),
        "native_audio_resume" => json!(native_audio_resume(win, state).await?),
        "native_audio_stop" => json!(native_audio_stop(win, state).await?),
        "native_audio_seek" => json!(native_audio_seek(win, state, arg(&args, "time")?).await?),
        "native_audio_set_volume" => json!(native_audio_set_volume(win, state, arg(&args, "volume")?).await?),
        "native_audio_set_crossfade" => json!(native_audio_set_crossfade(win, state, arg(&args, "seconds")?).await?),
        "native_audio_state" => json!(native_audio_state(win, state).await?),
        "updates_state" => json!(updates_state(win, state).await?),
        "updates_check" => json!(updates_check(app.clone(), win, state).await?),
        "updates_download" => json!(updates_download(win, state).await?),
        "updates_install" => json!(updates_install(app.clone(), win, state).await?),
        "choose_folder" => json!(choose_folder(app.clone(), win, state).await?),
        "clipboard_read" => json!(clipboard_read(app.clone(), win, state).await?),
        "clipboard_write" => json!(clipboard_write(app.clone(), win, state, arg(&args, "text")?).await?),
        "show_file" => json!(show_file(app.clone(), win, state, arg(&args, "id")?).await?),
        "export_tracks" => json!(export_tracks(app.clone(), win, state, arg(&args, "ids")?).await?),
        "backup_create" => json!(backup_create(app.clone(), win, state).await?),
        "backup_restore" => json!(backup_restore(app.clone(), win, state).await?),
        "open_auth_url" => json!(open_auth_url(app.clone(), win, state, arg(&args, "url")?).await?),
        "open_source" => json!(open_source(app.clone(), win, state, arg(&args, "url")?).await?),
        "fetch_genius_page" => json!(fetch_genius_page(app.clone(), win, state, arg(&args, "req")?).await?),
        _ => return Err("Unknown desktop command".into()),
    };
    Ok(response)
}
