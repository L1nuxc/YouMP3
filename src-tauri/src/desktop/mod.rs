pub mod updater;

use crate::audio::smtc::SmtcController;
use crate::audio::stream_source::SharedAudioStream;
use crate::audio::{symphonia_hint_for_mime, DeckSource, NativeAudioEngine, NativePlayerState};
use crate::AppState;
use futures_util::StreamExt;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::Deserialize;
use souvlaki::MediaControlEvent;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Notify;
use url::Url;

pub mod bridge;
pub const BRIDGE_JS: &str = include_str!("bridge.js");
pub const SPLASH_HTML: &str = include_str!("splash.html");

const ALLOWED_SOURCE_HOSTS: &[&str] = &[
    "www.youtube.com",
    "youtube.com",
    "soundcloud.com",
    "www.soundcloud.com",
    "on.soundcloud.com",
    "m.soundcloud.com",
    "youtu.be",
    "music.youtube.com",
    "m.youtube.com",
    "www.deezer.com",
    "deezer.com",
];

// A slow resolver must never install a deck after a newer play/stop command.
#[derive(Default)]
pub struct AudioRequests {
    play: u64,
    preload: u64,
    next: Option<NativePlayRequest>,
}

impl AudioRequests {
    fn reset(&mut self) -> u64 {
        self.play += 1;
        self.preload += 1;
        self.next = None;
        self.play
    }
}

pub struct DesktopState {
    pub requests: parking_lot::Mutex<AudioRequests>,
    pub bridge: bridge::Bridge,
    pub app_state: Arc<AppState>,
    pub port: u16,
    pub origin: String,
    pub updater: Arc<updater::UpdaterManager>,
    pub audio: Arc<NativeAudioEngine>,
    pub smtc: Arc<SmtcController>,
    pub revealed: AtomicBool,
    pub closing: AtomicBool,
    pub close_requested: AtomicBool,
    pub in_tray: AtomicBool,
    pub webview_unloaded: AtomicBool,
    pub minimize_to_tray: AtomicBool,
    pub flush_notify: Arc<Notify>,
}

fn verify_trusted(window: &WebviewWindow, origin: &str) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Недопустимый источник".into());
    }
    let url = window.url().map_err(|_| "Недопустимый источник".to_string())?;
    let frame_origin = url.origin().ascii_serialization();
    if frame_origin != origin {
        return Err("Недопустимый источник".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn reveal_main_window(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Ok(());
    }
    reveal_main_inner(&app, &state);
    Ok(())
}

pub fn reveal_main_inner(app: &AppHandle, state: &DesktopState) {
    if state.revealed.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.show();
        let _ = main.set_focus();
    }
    if let Some(splash) = app.get_webview_window("splash") {
        let _ = splash.destroy();
    }
}

pub fn hide_main_to_tray(app: &AppHandle, state: &DesktopState, unload_webview: bool) {
    state.in_tray.store(true, Ordering::SeqCst);
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.hide();
        if unload_webview && !state.webview_unloaded.swap(true, Ordering::SeqCst) {
            if let Ok(blank) = Url::parse("about:blank") {
                let _ = main.navigate(blank);
            }
        }
    }
}

pub fn show_main_from_tray(app: &AppHandle, state: &DesktopState) {
    state.in_tray.store(false, Ordering::SeqCst);
    if let Some(main) = app.get_webview_window("main") {
        if state.webview_unloaded.swap(false, Ordering::SeqCst) {
            if let Ok(url) = Url::parse(&state.origin) {
                let _ = main.navigate(url);
            }
        }
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
}

#[tauri::command]
pub async fn window_hide_to_tray(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    unload_webview: Option<bool>,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    hide_main_to_tray(&app, &state, unload_webview.unwrap_or(false));
    Ok(())
}

#[tauri::command]
pub async fn window_set_minimize_to_tray(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    enabled: bool,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    state.minimize_to_tray.store(enabled, Ordering::SeqCst);
    Ok(())
}

#[tauri::command]
pub async fn confirm_exit_flush(state: State<'_, Arc<DesktopState>>) -> Result<(), String> {
    state.flush_notify.notify_one();
    Ok(())
}

#[tauri::command]
pub async fn window_start_dragging(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    window.start_dragging().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn window_set_zoom(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    factor: f64,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    let clamped = factor.clamp(0.4, 2.5);
    window.set_zoom(clamped).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn window_control(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    action: String,
) -> Result<serde_json::Value, String> {
    verify_trusted(&window, &state.origin)?;
    match action.as_str() {
        "minimize" => {
            window.minimize().map_err(|e| e.to_string())?;
            Ok(serde_json::Value::Null)
        }
        "maximize" => {
            let max = window.is_maximized().unwrap_or(false);
            if max {
                window.unmaximize().map_err(|e| e.to_string())?;
            } else {
                window.maximize().map_err(|e| e.to_string())?;
            }
            Ok(serde_json::Value::Null)
        }
        "close" => {
            window.close().map_err(|e| e.to_string())?;
            Ok(serde_json::Value::Null)
        }
        "state" => {
            let max = window.is_maximized().unwrap_or(false);
            Ok(serde_json::Value::Bool(max))
        }
        _ => Err("Неизвестное действие окна".into()),
    }
}

// --- Native Rust Audio Engine + SMTC Tauri Commands ---

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativePlayRequest {
    pub track_id: String,
    pub stream_url: String,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub duration_sec: f64,
    #[serde(default)]
    pub start_sec: f64,
    #[serde(default = "default_true")]
    pub autoplay: bool,
}

fn default_true() -> bool {
    true
}

async fn resolve_deck_source(
    state: &DesktopState,
    req: &NativePlayRequest,
) -> Result<Option<DeckSource>, String> {
    // 1) Local downloaded/imported studio job file -> instant 0ms local file open
    if let Some(ref jid) = req.job_id {
        if let Ok(path) = state.app_state.file_for(jid) {
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "mp3" | "m4a" | "mp4" | "aac" | "flac" | "wav" | "ogg") {
                return Ok(Some(DeckSource::LocalFile { path, hint_ext: ext }));
            }
            return Ok(None); // Fallback to HTML5 <audio> (e.g. opus)
        }
    }

    // 2) Disk-cached catalog track -> instant 0ms local file open
    let profile = if req.mode.as_deref() == Some("studio") {
        &state.app_state.studio
    } else {
        &state.app_state.listener
    };
    if let Some(cached_path) = profile.resolver.cached_file_path(&req.track_id) {
        let ext = cached_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "mp3" | "m4a" | "mp4" | "aac" | "flac" | "wav" | "ogg") {
            return Ok(Some(DeckSource::LocalFile {
                path: cached_path,
                hint_ext: ext,
            }));
        }
        return Ok(None);
    }

    // 3) Local HTTP server stream (hits RAM PrewarmCache 192 KB in <1 ms or All-At-Once Race!)
    if !req.stream_url.starts_with('/') {
        return Ok(None);
    }
    let local_url = format!("{}{}", state.origin, req.stream_url);
    // Never let a configured media proxy intercept loopback playback. Bound the
    // header wait separately from the transfer of a long track.
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .read_timeout(Duration::from_secs(30)).build().map_err(|e| e.to_string())?;
    let resp = tokio::time::timeout(Duration::from_secs(12), client.get(local_url).send())
        .await.map_err(|_| "Audio stream timeout".to_string())?.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("Audio stream HTTP {}", resp.status().as_u16()));
    }
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("audio/mp4")
        .to_string();
    let Some(hint_ext) = symphonia_hint_for_mime(&ct) else {
        return Ok(None); // e.g. audio/webm (Opus) -> clean HTML5 <audio> fallback
    };
    let total_len = resp.content_length();
    let shared = SharedAudioStream::new(total_len);
    shared.estimate_duration(req.duration_sec);
    let shared_feeder = shared.clone();

    tokio::spawn(async move {
        let mut bytes_stream = resp.bytes_stream();
        while let Some(item) = bytes_stream.next().await {
            if shared_feeder.is_cancelled() { return; }
            match item {
                Ok(chunk) => shared_feeder.push(&chunk),
                Err(_) => {
                    shared_feeder.fail();
                    return;
                }
            }
        }
        shared_feeder.finish();
    });

    Ok(Some(DeckSource::Stream {
        stream: shared,
        hint_ext: hint_ext.to_string(),
    }))
}

#[tauri::command]
pub async fn native_audio_capabilities(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<serde_json::Value, String> {
    verify_trusted(&window, &state.origin)?;
    Ok(serde_json::json!({
        "available": state.audio.is_available(),
        "sampleRate": state.audio.output_sample_rate(),
    }))
}

#[tauri::command]
pub async fn native_audio_play(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    req: NativePlayRequest,
) -> Result<serde_json::Value, String> {
    verify_trusted(&window, &state.origin)?;
    if !state.audio.is_available() {
        return Ok(serde_json::json!({ "ok": false, "fallback": true }));
    }
    let ticket = state.requests.lock().reset();
    let result = resolve_deck_source(&state, &req).await;
    let requests = state.requests.lock();
    if ticket != requests.play { return Ok(serde_json::json!({"ok":false,"cancelled":true})); }
    match result {
        Ok(Some(source)) => {
            state.audio.play(
                req.track_id.clone(),
                source,
                req.duration_sec,
                req.start_sec,
                req.autoplay,
            );
            state.smtc.update_metadata(
                &req.title,
                &req.artist,
                &req.album,
                if req.cover_url.is_empty() {
                    None
                } else {
                    Some(req.cover_url.as_str())
                },
                req.duration_sec,
            );
            state
                .smtc
                .update_playback(req.autoplay, req.start_sec, true);
            Ok(serde_json::json!({ "ok": true, "fallback": false }))
        }
        Ok(None) => Ok(serde_json::json!({ "ok": false, "fallback": true })),
        Err(e) => Err(e),
    }
}

#[tauri::command]
pub async fn native_audio_preload(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    req: NativePlayRequest,
) -> Result<serde_json::Value, String> {
    verify_trusted(&window, &state.origin)?;
    if !state.audio.is_available() {
        return Ok(serde_json::json!({ "ok": false }));
    }
    let ticket = {
        let mut requests = state.requests.lock();
        requests.preload += 1;
        requests.next = None;
        requests.preload
    };
    let result = resolve_deck_source(&state, &req).await;
    let mut requests = state.requests.lock();
    if ticket != requests.preload { return Ok(serde_json::json!({"ok":false})); }
    match result {
        Ok(Some(source)) => {
            state
                .audio
                .preload_next(req.track_id.clone(), source, req.duration_sec);
            requests.next = Some(req);
            Ok(serde_json::json!({ "ok": true }))
        }
        _ => Ok(serde_json::json!({ "ok": false })),
    }
}

#[tauri::command]
pub async fn native_audio_crossfade(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    duration_sec: f32,
    track_id: Option<String>,
) -> Result<bool, String> {
    verify_trusted(&window, &state.origin)?;
    let mut requests = state.requests.lock();
    let Some(next) = requests.next.as_ref() else { return Ok(false); };
    if track_id.as_ref().is_some_and(|id| id != &next.track_id) || !state.audio.start_crossfade(duration_sec) {
        return Ok(false);
    }
    state.smtc.update_metadata(&next.title, &next.artist, &next.album, Some(&next.cover_url), next.duration_sec);
    state.smtc.update_playback(true, 0.0, true);
    requests.next = None;
    Ok(true)
}

#[tauri::command]
pub async fn native_audio_pause(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    state.audio.pause();
    let snap = state.audio.snapshot(false);
    state.smtc.update_playback(false, snap.time, snap.active);
    Ok(())
}

#[tauri::command]
pub async fn native_audio_resume(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    state.audio.resume();
    let snap = state.audio.snapshot(false);
    state.smtc.update_playback(true, snap.time, snap.active);
    Ok(())
}

#[tauri::command]
pub async fn native_audio_stop(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    state.requests.lock().reset();
    state.audio.stop();
    state.smtc.stop();
    Ok(())
}

#[tauri::command]
pub async fn native_audio_seek(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    time: f64,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    state.audio.seek(time);
    let snap = state.audio.snapshot(false);
    state
        .smtc
        .update_playback(snap.playing, time.max(0.0), snap.active);
    Ok(())
}

#[tauri::command]
pub async fn native_audio_set_volume(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    volume: f32,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    state.audio.set_volume(volume);
    Ok(())
}

#[tauri::command]
pub async fn native_audio_set_crossfade(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    seconds: f32,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    state.audio.set_crossfade(seconds);
    Ok(())
}

#[tauri::command]
pub async fn native_audio_state(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<NativePlayerState, String> {
    verify_trusted(&window, &state.origin)?;
    Ok(state.audio.snapshot(true))
}

#[tauri::command]
pub async fn updates_state(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<updater::UpdateState, String> {
    verify_trusted(&window, &state.origin)?;
    Ok(state.updater.get_state())
}

#[tauri::command]
pub async fn updates_check(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<updater::UpdateState, String> {
    verify_trusted(&window, &state.origin)?;
    Ok(state.updater.check(&app).await)
}

#[tauri::command]
pub async fn updates_download(
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<updater::UpdateState, String> {
    verify_trusted(&window, &state.origin)?;
    Ok(state.updater.download().await)
}

#[tauri::command]
pub async fn updates_install(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<serde_json::Value, String> {
    verify_trusted(&window, &state.origin)?;
    flush_before_exit(&window, &state).await;
    state.closing.store(true, Ordering::SeqCst);
    let result = state
        .updater
        .install(&app, state.app_state.is_busy())
        .await;
    if result.get("error").is_some() {
        state.closing.store(false, Ordering::SeqCst);
    }
    Ok(result)
}

#[tauri::command]
pub async fn choose_folder(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<crate::models::Settings, String> {
    verify_trusted(&window, &state.origin)?;
    let default_dir = {
        let s = state.app_state.settings.read();
        if !s.folder.is_empty() {
            PathBuf::from(&s.folder)
        } else {
            dirs::download_dir().unwrap_or_else(|| state.app_state.downloads_dir.clone())
        }
    };

    let picked = tokio::task::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_directory(default_dir)
            .blocking_pick_folder()
    })
    .await
    .map_err(|e| e.to_string())?;

    if let Some(fp) = picked {
        if let Ok(path) = fp.into_path() {
            let folder_str = path.to_string_lossy().to_string();
            return state
                .app_state
                .set_folder(folder_str)
                .await
                .map_err(|e| e.to_string());
        }
    }
    Ok(state.app_state.settings.read().clone())
}

#[tauri::command]
pub async fn clipboard_read(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<String, String> {
    verify_trusted(&window, &state.origin)?;
    Ok(app.clipboard().read_text().unwrap_or_default())
}

#[tauri::command]
pub async fn clipboard_write(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    text: String,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    let clipped: String = text.chars().take(4096).collect();
    app.clipboard().write_text(clipped).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn show_file(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    id: String,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    let file_path = state.app_state.file_for(&id).map_err(|e| e.to_string())?;
    app.opener()
        .reveal_item_in_dir(file_path)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn export_tracks(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    ids: Vec<String>,
) -> Result<serde_json::Value, String> {
    verify_trusted(&window, &state.origin)?;
    if ids.len() > 1000 {
        return Err("Выберите до 1000 треков.".into());
    }
    let picked = tokio::task::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Папка для экспорта треков")
            .blocking_pick_folder()
    })
    .await
    .map_err(|e| e.to_string())?;

    let Some(fp) = picked else {
        return Ok(serde_json::Value::Null);
    };
    let folder = fp.into_path().map_err(|e| e.to_string())?;
    let count = state
        .app_state
        .export_to(&ids, &folder)
        .await
        .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "count": count }))
}

#[tauri::command]
pub async fn backup_create(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<serde_json::Value, String> {
    verify_trusted(&window, &state.origin)?;
    let picked = tokio::task::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Папка для резервной копии")
            .blocking_pick_folder()
    })
    .await
    .map_err(|e| e.to_string())?;

    let Some(fp) = picked else {
        return Ok(serde_json::Value::Null);
    };
    let folder = fp.into_path().map_err(|e| e.to_string())?;
    let created = state
        .app_state
        .backup_to(&folder)
        .await
        .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "folder": created.to_string_lossy().to_string() }))
}

#[tauri::command]
pub async fn backup_restore(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
) -> Result<serde_json::Value, String> {
    verify_trusted(&window, &state.origin)?;
    let picked = tokio::task::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Папка YouMP3-backup с файлом backup.json")
            .blocking_pick_folder()
    })
    .await
    .map_err(|e| e.to_string())?;

    let Some(fp) = picked else {
        return Ok(serde_json::Value::Null);
    };
    let folder = fp.into_path().map_err(|e| e.to_string())?;
    let res = state
        .app_state
        .restore_from(&folder)
        .await
        .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "count": res.0, "collections": res.1 }))
}

#[tauri::command]
pub async fn open_auth_url(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    url: String,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    let u = Url::parse(&url).map_err(|_| "Недопустимая ссылка авторизации".to_string())?;
    if u.scheme() != "http"
        || u.host_str() != Some("localhost")
        || u.port() != Some(state.port)
        || u.path() != "/auth-google.html"
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return Err("Недопустимая ссылка авторизации".into());
    }
    app.opener()
        .open_url(u.as_str(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn open_source(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    url: String,
) -> Result<(), String> {
    verify_trusted(&window, &state.origin)?;
    let u = Url::parse(&url).map_err(|_| "Недопустимая ссылка".to_string())?;
    let host = u.host_str().unwrap_or("");
    if u.scheme() != "https"
        || !ALLOWED_SOURCE_HOSTS.contains(&host)
        || !u.username().is_empty()
        || u.password().is_some()
        || u.port().is_some()
    {
        return Err("Недопустимая ссылка".into());
    }
    app.opener()
        .open_url(u.as_str(), None::<&str>)
        .map_err(|e| e.to_string())
}

pub async fn flush_before_exit(window: &WebviewWindow, state: &DesktopState) {
    state.app_state.wait_for_maintenance().await;
    if state.webview_unloaded.load(Ordering::SeqCst) {
        return;
    }
    let notified = state.flush_notify.notified();
    if state.bridge.send("flush-before-exit", ()) || window.eval("window.__yoump3RunFlushBeforeExit?.()").is_ok() {
        let _ = tokio::time::timeout(std::time::Duration::from_millis(2500), notified).await;
    }
}

fn dispatch_media_key_to_ui(app: &AppHandle, state: &DesktopState, action: &str, value: Option<f64>) {
    if state.webview_unloaded.load(Ordering::SeqCst) {
        return;
    }
    if state.bridge.send("media-key", (action, value)) { return; }
    if let Some(main) = app.get_webview_window("main") {
        let js = match value {
            Some(v) => format!("window.__yoump3MediaKey?.('{action}', {v})"),
            None => format!("window.__yoump3MediaKey?.('{action}')"),
        };
        let _ = main.eval(&js);
    }
}

pub fn setup_smtc(win: &WebviewWindow, app: &AppHandle, desktop_state: &Arc<DesktopState>) {
    let hwnd_raw = win.window_handle().ok().and_then(|h| match h.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    });
    let app_c = app.clone();
    let st_c = desktop_state.clone();
    desktop_state.smtc.init(hwnd_raw, move |ev| match ev {
        MediaControlEvent::Play => {
            st_c.audio.resume();
            let snap = st_c.audio.snapshot(false);
            st_c.smtc.update_playback(true, snap.time, snap.active);
            dispatch_media_key_to_ui(&app_c, &st_c, "play", None);
        }
        MediaControlEvent::Pause => {
            st_c.audio.pause();
            let snap = st_c.audio.snapshot(false);
            st_c.smtc.update_playback(false, snap.time, snap.active);
            dispatch_media_key_to_ui(&app_c, &st_c, "pause", None);
        }
        MediaControlEvent::Toggle => {
            let now_playing = st_c.audio.toggle();
            let snap = st_c.audio.snapshot(false);
            st_c.smtc.update_playback(now_playing, snap.time, snap.active);
            dispatch_media_key_to_ui(&app_c, &st_c, "toggle", None);
        }
        MediaControlEvent::Stop => {
            st_c.audio.stop();
            st_c.smtc.stop();
            dispatch_media_key_to_ui(&app_c, &st_c, "stop", None);
        }
        MediaControlEvent::Next => {
            dispatch_media_key_to_ui(&app_c, &st_c, "next", None);
        }
        MediaControlEvent::Previous => {
            dispatch_media_key_to_ui(&app_c, &st_c, "previous", None);
        }
        MediaControlEvent::SetPosition(pos) => {
            let sec = pos.0.as_secs_f64();
            st_c.audio.seek(sec);
            dispatch_media_key_to_ui(&app_c, &st_c, "seek", Some(sec));
        }
        MediaControlEvent::SeekBy(dir, offset) => {
            let snap = st_c.audio.snapshot(false);
            let delta = offset.as_secs_f64();
            let target = match dir {
                souvlaki::SeekDirection::Forward => snap.time + delta,
                souvlaki::SeekDirection::Backward => (snap.time - delta).max(0.0),
            };
            st_c.audio.seek(target);
            dispatch_media_key_to_ui(&app_c, &st_c, "seek", Some(target));
        }
        _ => {}
    });
}

pub fn setup_tray(app: &AppHandle, desktop_state: Arc<DesktopState>) -> tauri::Result<()> {
    let show_item = MenuItemBuilder::with_id("tray_show", "Показать / Скрыть").build(app)?;
    let play_item = MenuItemBuilder::with_id("tray_play_pause", "Воспроизвести / Пауза").build(app)?;
    let next_item = MenuItemBuilder::with_id("tray_next", "Следующий трек").build(app)?;
    let prev_item = MenuItemBuilder::with_id("tray_prev", "Предыдущий трек").build(app)?;
    let unload_item =
        MenuItemBuilder::with_id("tray_unload", "Фоновый режим (выгрузить окно)").build(app)?;
    let quit_item = MenuItemBuilder::with_id("tray_quit", "Выход").build(app)?;

    let menu = MenuBuilder::new(app)
        .items(&[
            &show_item,
            &play_item,
            &next_item,
            &prev_item,
            &unload_item,
            &quit_item,
        ])
        .build()?;

    let st_menu = desktop_state.clone();
    let st_click = desktop_state;

    let mut builder = TrayIconBuilder::with_id("yoump3-tray")
        .tooltip("YouMP3")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "tray_show" => {
                if st_menu.in_tray.load(Ordering::SeqCst) {
                    show_main_from_tray(app, &st_menu);
                } else {
                    hide_main_to_tray(app, &st_menu, false);
                }
            }
            "tray_play_pause" => {
                let playing = st_menu.audio.toggle();
                let snap = st_menu.audio.snapshot(false);
                st_menu.smtc.update_playback(playing, snap.time, snap.active);
                dispatch_media_key_to_ui(app, &st_menu, "toggle", None);
            }
            "tray_next" => {
                dispatch_media_key_to_ui(app, &st_menu, "next", None);
            }
            "tray_prev" => {
                dispatch_media_key_to_ui(app, &st_menu, "previous", None);
            }
            "tray_unload" => {
                hide_main_to_tray(app, &st_menu, true);
            }
            "tray_quit" => {
                if st_menu.close_requested.swap(true, Ordering::SeqCst) {
                    return;
                }
                let app_c = app.clone();
                let st_c = st_menu.clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(main) = app_c.get_webview_window("main") {
                        flush_before_exit(&main, &st_c).await;
                        st_c.closing.store(true, Ordering::SeqCst);
                        st_c.audio.shutdown();
                        st_c.smtc.stop();
                        st_c.app_state.shutdown();
                        let _ = main.destroy();
                    } else {
                        st_c.closing.store(true, Ordering::SeqCst);
                        st_c.audio.shutdown();
                        st_c.smtc.stop();
                        st_c.app_state.shutdown();
                    }
                    app_c.exit(0);
                });
            }
            _ => {}
        })
        .on_tray_icon_event(move |tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                show_main_from_tray(app, &st_click);
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let _ = builder.build(app)?;
    Ok(())
}

/// Streams native audio state & realtime FFT spectrum (`bass`, `mids`, `highs`, `pulse`, `pace`)
/// to the WebView2 UI at ~30 Hz when active and visible, and pauses UI pushes when hidden in tray.
pub fn spawn_audio_telemetry(app: AppHandle, state: Arc<DesktopState>) {
    tauri::async_runtime::spawn(async move {
        let mut last_active = false;
        let mut last_playing = false;
        let mut last_ended = false;
        let mut smtc_tick: u32 = 0;

        loop {
            if state.closing.load(Ordering::Relaxed) {
                break;
            }
            let hidden = state.in_tray.load(Ordering::Relaxed)
                || state.webview_unloaded.load(Ordering::Relaxed);
            let snap = state.audio.snapshot(!hidden);

            smtc_tick = smtc_tick.wrapping_add(1);
            if snap.playing != last_playing || (snap.active && smtc_tick % 16 == 0) {
                state
                    .smtc
                    .update_playback(snap.playing, snap.time, snap.active);
            }

            let changed = snap.active != last_active
                || snap.playing != last_playing
                || snap.ended != last_ended;
            last_active = snap.active;
            last_playing = snap.playing;
            last_ended = snap.ended;

            if !state.webview_unloaded.load(Ordering::Relaxed) && (snap.active || changed)
                && !state.bridge.send("native-state", &snap) {
                if let Some(main) = app.get_webview_window("main") {
                    if let Ok(json_str) = serde_json::to_string(&snap) {
                        let _ = main.eval(&format!(
                            "window.__yoump3NativePlayerState?.({json_str})"
                        ));
                    }
                }
            }

            let sleep_ms = if !hidden && (snap.playing || snap.loading) {
                33 // ~30 fps for smooth FFT visualizer, jelly slider, and synced lyrics
            } else {
                220
            };
            tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
        }
    });
}

pub fn create_splash_window(app: &AppHandle, version: &str) -> tauri::Result<WebviewWindow> {
    let safe_ver: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    let html = SPLASH_HTML.replace("__VERSION__", &safe_ver);
    let data_url = format!("data:text/html;charset=utf-8,{}", urlencoding::encode(&html));
    let url = Url::parse(&data_url).expect("valid splash data url");

    WebviewWindowBuilder::new(app, "splash", WebviewUrl::External(url))
        .title("YouMP3")
        .inner_size(390.0, 242.0)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .decorations(false)
        .background_color(tauri::window::Color(11, 11, 11, 255))
        .center()
        .visible(true)
        .build()
}

pub fn create_main_window(
    app: &AppHandle,
    desktop_state: Arc<DesktopState>,
) -> tauri::Result<WebviewWindow> {
    let url = Url::parse(&desktop_state.origin).expect("valid local origin");
    let origin_guard = desktop_state.origin.clone();

    let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
        .title("YouMP3")
        .inner_size(1440.0, 960.0)
        .min_inner_size(760.0, 640.0)
        .decorations(false)
        .background_color(tauri::window::Color(11, 11, 11, 255))
        .center()
        .visible(false)
        .initialization_script(desktop_state.bridge.script(&desktop_state.origin))
        .on_navigation(move |nav_url| {
            nav_url.as_str() == "about:blank"
                || nav_url.origin().ascii_serialization() == origin_guard
        })
        .build()?;

    setup_smtc(&win, app, &desktop_state);
    let _ = setup_tray(app, desktop_state.clone());
    spawn_audio_telemetry(app.clone(), desktop_state.clone());

    let win_clone = win.clone();
    let state_clone = desktop_state.clone();
    let app_close = app.clone();
    let last_max = Arc::new(AtomicBool::new(false));
    let last_max_clone = last_max.clone();

    win.on_window_event(move |event| match event {
        WindowEvent::Resized(_) => {
            if let Ok(is_max) = win_clone.is_maximized() {
                if last_max_clone.swap(is_max, Ordering::SeqCst) != is_max {
                    if !state_clone.bridge.send("window-maximized", is_max) {
                    let _ = win_clone.eval(&format!(
                        "window.__yoump3OnWindowMaximized?.({})",
                        if is_max { "true" } else { "false" }
                    ));
                    }
                    let _ = win_clone.emit("window-maximized", is_max);
                }
            }
        }
        WindowEvent::CloseRequested { api, .. } => {
            if state_clone.closing.load(Ordering::SeqCst) {
                return;
            }
            api.prevent_close();
            if state_clone.minimize_to_tray.load(Ordering::SeqCst) {
                hide_main_to_tray(&app_close, &state_clone, false);
                return;
            }
            if state_clone.close_requested.swap(true, Ordering::SeqCst) {
                return;
            }
            let win_c = win_clone.clone();
            let st_c = state_clone.clone();
            let app_c = app_close.clone();
            tauri::async_runtime::spawn(async move {
                flush_before_exit(&win_c, &st_c).await;
                st_c.closing.store(true, Ordering::SeqCst);
                st_c.audio.shutdown();
                st_c.smtc.stop();
                st_c.app_state.shutdown();
                let _ = win_c.destroy();
                app_c.exit(0);
            });
        }
        _ => {}
    });

    // Fallback reveal timer (1500ms) matching Electron main.cjs
    let app_fallback = app.clone();
    let state_fallback = desktop_state.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        reveal_main_inner(&app_fallback, &state_fallback);
    });

    Ok(win)
}
