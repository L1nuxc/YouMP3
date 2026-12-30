pub mod updater;

use crate::audio::smtc::SmtcController;
use crate::audio::stream_source::SharedAudioStream;
use crate::audio::{symphonia_hint_for_mime, DeckSource, NativeAudioEngine, NativePlayerState};
use crate::AppState;
use futures_util::StreamExt;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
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
    "music.yandex.ru",
    "music.yandex.com",
    "music.yandex.kz",
    "music.yandex.by",
    "music.apple.com",
    "www.deezer.com",
    "deezer.com",
    "genius.com",
    "www.genius.com",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowBounds {
    pub width: f64,
    pub height: f64,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub maximized: bool,
}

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
    pub tray_ready: AtomicBool,
    pub tray_path: std::path::PathBuf,
    pub flush_notify: Arc<Notify>,
    pub genius_lock: Arc<tokio::sync::Mutex<()>>,
    pub window_bounds: parking_lot::Mutex<Option<WindowBounds>>,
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
    if !state.tray_ready.load(Ordering::SeqCst) { return; }
    state.app_state.active().firebase_sync.set_hidden(true);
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
    state.app_state.active().firebase_sync.set_hidden(false);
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
    if enabled && !state.tray_ready.load(Ordering::SeqCst) {return Err("Трей недоступен".into())}
    std::fs::write(&state.tray_path,if enabled{"tray"}else{"exit"}).map_err(|e|e.to_string())?;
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
        "closeBehavior" => Ok(serde_json::json!({"available":state.tray_ready.load(Ordering::SeqCst),"tray":state.minimize_to_tray.load(Ordering::SeqCst)})),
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
    #[serde(default)]
    pub queue_token: String,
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
    let active = state.app_state.active();
    // 1) Local downloaded/imported studio job file -> instant 0ms local file open
    if let Some(ref jid) = req.job_id {
        if let Ok(path) = active.file_for(jid) {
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
    let profile = &active.listener;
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
        .read_timeout(Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
    let resp = tokio::time::timeout(Duration::from_secs(20), client.get(local_url).header("x-yoump3-profile", &active.profile_epoch).send())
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
    let supports_range = resp
        .headers()
        .get("accept-ranges")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("bytes"));
    let shared = SharedAudioStream::new(total_len);
    shared.estimate_duration(req.duration_sec);

    // Attach priority HTTP Range fetcher so forward seeks jump straight to target bytes without waiting for sequential download
    if supports_range {
        if let Some(total) = total_len {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<u64>();
            shared.attach_range_fetcher(tx);
            let range_shared = shared.clone();
            let range_client = client.clone();
            let range_epoch = active.profile_epoch.clone();
            let range_url = format!("{}{}", state.origin, req.stream_url);
            tokio::spawn(async move {
                const PRIORITY_CHUNK: u64 = 512 * 1024;
                while let Some(mut offset) = rx.recv().await {
                    // Drain any queued older offsets and serve the latest seek target first
                    while let Ok(newer) = rx.try_recv() {
                        offset = newer;
                    }
                    if range_shared.is_cancelled() || offset >= total {
                        break;
                    }
                    let end = (offset + PRIORITY_CHUNK - 1).min(total - 1);
                    let header_val = format!("bytes={offset}-{end}");
                    if let Ok(Ok(r)) = tokio::time::timeout(
                        Duration::from_secs(8),
                        range_client
                            .get(&range_url)
                            .header("x-yoump3-profile", &range_epoch)
                            .header("Range", header_val)
                            .send(),
                    )
                    .await
                    {
                        if r.status() == reqwest::StatusCode::PARTIAL_CONTENT
                            && r.headers().get("content-range").and_then(|v| v.to_str().ok())
                                .is_some_and(|v| crate::services::resolver::valid_content_range(v, offset, end, total))
                        {
                            if let Ok(bytes) = r.bytes().await {
                                if !range_shared.is_cancelled() && bytes.len() as u64 == end - offset + 1 {
                                    range_shared.push_range(offset as usize, &bytes);
                                }
                            }
                        }
                    }
                }
            });
        }
    }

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
    let (ticket, promoted) = {
        let mut requests = state.requests.lock();
        let reuse = req.start_sec == 0.0 && !req.queue_token.is_empty()
            && requests.next.as_ref().is_some_and(|n| n.track_id == req.track_id
                && n.queue_token == req.queue_token && n.start_sec == 0.0
                && n.job_id == req.job_id && n.stream_url == req.stream_url)
            && state.audio.promote_ready(&req.track_id, req.autoplay);
        if !reuse { state.audio.stop(); }
        (requests.reset(), reuse)
    };
    let result = if promoted { Ok(None) } else { resolve_deck_source(&state, &req).await };
    let requests = state.requests.lock();
    if ticket != requests.play { return Ok(serde_json::json!({"ok":false,"cancelled":true})); }
    match result {
        Ok(source) if promoted || source.is_some() => {
            if let Some(source) = source {
                state.audio.play(
                req.track_id.clone(),
                source,
                req.duration_sec,
                req.start_sec,
                req.autoplay,
                );
            }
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
        Ok(_) => Ok(serde_json::json!({ "ok": false, "fallback": true })),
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
        state.audio.discard_preload();
        if req.track_id.is_empty() { return Ok(serde_json::json!({"ok":true})); }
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
        .install(&app, state.app_state.active().is_busy())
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
    let active = state.app_state.active();
    let default_dir = {
        let s = active.settings.read();
        if !s.folder.is_empty() {
            PathBuf::from(&s.folder)
        } else {
            dirs::download_dir().unwrap_or_else(|| active.downloads_dir.clone())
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
            return active
                .set_folder(folder_str)
                .await
                .map_err(|e| e.to_string());
        }
    }
    let settings = active.settings.read().clone();
    Ok(settings)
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
    let file_path = state.app_state.active().file_for(&id).map_err(|e| e.to_string())?;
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
    let active = state.app_state.active();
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
    let count = active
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
    let active = state.app_state.active();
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
    let created = active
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
    let active = state.app_state.active();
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
    let res = active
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeniusFetchRequest {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub song_url: String,
    #[serde(default)]
    pub song_id: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
}

fn is_valid_genius_url(raw: &str) -> bool {
    let Ok(u) = Url::parse(raw) else { return false };
    u.scheme() == "https"
        && matches!(u.host_str(), Some("genius.com" | "www.genius.com"))
        && u.username().is_empty()
        && u.password().is_none()
        && u.port().is_none()
}

/// Uses a hidden WebView2 window on `https://genius.com` to bypass Cloudflare 403 keyless,
/// running same-origin searches/referents/lyrics DOM extraction inside Chromium and returning
/// structured JSON back to Rust over intercepted `https://genius-result.yoump3.invalid/` chunks.
#[tauri::command]
pub async fn fetch_genius_page(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, Arc<DesktopState>>,
    req: GeniusFetchRequest,
) -> Result<serde_json::Value, String> {
    verify_trusted(&window, &state.origin)?;
    let _guard = state.genius_lock.lock().await;

    if let Some(old) = app.get_webview_window("genius-fetch") {
        let _ = old.destroy();
        tokio::time::sleep(Duration::from_millis(80)).await;
    }

    let start_url_str = if !req.song_url.is_empty() && is_valid_genius_url(&req.song_url) {
        req.song_url.clone()
    } else {
        "https://genius.com/".to_string()
    };
    let start_url = Url::parse(&start_url_str).map_err(|_| "Invalid Genius URL".to_string())?;

    let req_cfg = serde_json::json!({
        "query": req.query,
        "songUrl": if is_valid_genius_url(&req.song_url) { req.song_url } else { String::new() },
        "songId": req.song_id,
        "title": req.title,
        "artist": req.artist,
    });
    let cfg_json = serde_json::to_string(&req_cfg).unwrap_or_else(|_| "{}".into());

    let init_script = format!(
        r#"(function () {{
  if (window.__ymGeniusRunner) return;
  window.__ymGeniusRunner = true;
  const CFG = {cfg_json};
  const sendChunks = async (payload) => {{
    const text = JSON.stringify(payload);
    const enc = encodeURIComponent(text);
    const size = 9000;
    const total = Math.max(1, Math.ceil(enc.length / size));
    for (let i = 0; i < total; i++) {{
      const slice = enc.slice(i * size, (i + 1) * size);
      location.href = 'https://genius-result.yoump3.invalid/chunk?i=' + i + '&n=' + total + '&d=' + slice;
      await new Promise((r) => setTimeout(r, 24));
    }}
    location.href = 'https://genius-result.yoump3.invalid/done';
  }};
  const escHtml = (s) => String(s || '').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;').replace(/'/g,'&#39;');
  const safeUrl = (raw) => {{
    const t = String(raw || '').trim();
    if (!t) return '';
    const full = t.startsWith('//') ? 'https:' + t : t.startsWith('/') ? 'https://genius.com' + t : t;
    try {{
      const u = new URL(full);
      return (u.protocol === 'https:' || u.protocol === 'http:') ? u.href : '';
    }} catch {{ return ''; }}
  }};
  const domToSafeHtml = (root) => {{
    const images = [];
    const walk = (n, d = 0) => {{
      if (!n || d > 24) return '';
      if (typeof n === 'string') return escHtml(n);
      if (typeof n !== 'object') return '';
      const tag = String(n.tag || '').toLowerCase();
      const attrs = n.attributes && typeof n.attributes === 'object' ? n.attributes : {{}};
      const ch = Array.isArray(n.children) ? n.children : [];
      const kids = () => ch.map((c) => walk(c, d + 1)).join('');
      if (!tag || tag === 'root' || tag === 'div' || tag === 'span') return kids();
      if (tag === 'br') return '<br />';
      if (tag === 'img') {{
        const url = safeUrl(attrs.src || attrs['data-src']);
        if (!url) return '';
        if (!images.includes(url) && images.length < 12) images.push(url);
        return '<figure class="genius-ann-media"><img src="' + escHtml(url) + '" alt="' + escHtml(attrs.alt || '') + '" loading="lazy" decoding="async" referrerpolicy="no-referrer" /></figure>';
      }}
      if (tag === 'a') {{
        const url = safeUrl(attrs.href);
        const inner = kids();
        if (!url) return inner;
        const s = escHtml(url);
        return '<a class="genius-ann-link" href="' + s + '" data-action="open-genius-url" data-url="' + s + '" rel="noopener noreferrer">' + (inner.trim() ? inner : s) + '</a>';
      }}
      if (tag === 'iframe') {{
        const url = safeUrl(attrs.src);
        if (!url) return '';
        const label = (url.includes('youtube') || url.includes('youtu.be')) ? 'Смотреть видео на YouTube' : 'Открыть встроенный материал';
        const s = escHtml(url);
        return '<p><a class="genius-ann-embed-link" href="' + s + '" data-action="open-genius-url" data-url="' + s + '" rel="noopener noreferrer">' + label + ' ↗</a></p>';
      }}
      if (['p','blockquote','strong','b','em','i','ul','ol','li'].includes(tag)) {{
        const inner = kids();
        return inner.trim() ? '<' + tag + '>' + inner + '</' + tag + '>' : '';
      }}
      return kids();
    }};
    return {{ body_html: walk(root).trim(), images }};
  }};
  const junkRe = /^(?:\d+\s+Contributors?.*|Translations?.*|See\s+.*\s+Live.*|Get tickets.*|You might also like.*|\d*Embed)$/i;
  const extractLinesFromDoc = (doc) => {{
    let containers = Array.from(doc.querySelectorAll('[data-lyrics-container="true"]'));
    if (!containers.length) containers = Array.from(doc.querySelectorAll('[class*="Lyrics__Container"], .lyrics'));
    const lines = [];
    for (const orig of containers) {{
      const clone = orig.cloneNode(true);
      clone.querySelectorAll('[data-exclude-from-selection="true"], [class*="LyricsHeader"], script, style, svg, noscript').forEach((n) => n.remove());
      let curText = '';
      let curRef = null;
      const flush = () => {{
        const t = curText.replace(/\u00a0/g, ' ').replace(/\u200b/g, '').replace(/[ \t]+/g, ' ').trim();
        if (t && !junkRe.test(t)) {{
          const isHeader = /^\[[^\]]+\]$/.test(t);
          lines.push({{ text: t, is_header: isHeader, referent_id: isHeader ? null : curRef }});
        }}
        curText = '';
        curRef = null;
      }};
      const walk = (node, activeRef) => {{
        if (!node) return;
        if (node.nodeType === 3) {{
          const parts = String(node.nodeValue || '').split(/\r?\n/);
          for (let i = 0; i < parts.length; i++) {{
            if (i > 0) flush();
            if (parts[i]) {{
              curText += parts[i];
              if (activeRef && !curRef) curRef = activeRef;
            }}
          }}
          return;
        }}
        if (node.nodeType !== 1) return;
        const tag = node.tagName.toUpperCase();
        if (tag === 'BR') {{
          flush();
          return;
        }}
        let nextRef = activeRef;
        if (tag === 'A') {{
          const href = node.getAttribute('href') || '';
          const m = href.match(/^(?:https:\/\/genius\.com)?\/(\d+)\//);
          if (m) nextRef = m[1];
        }}
        for (const child of node.childNodes) walk(child, nextRef);
        if (tag === 'DIV' || tag === 'P') flush();
      }};
      walk(clone, null);
      flush();
    }}
    return lines;
  }};
  const waitForLyrics = async (maxMs = 4500) => {{
    const started = Date.now();
    while (Date.now() - started < maxMs) {{
      const found = extractLinesFromDoc(document);
      if (found.length) return found;
      await new Promise((r) => setTimeout(r, 220));
    }}
    return extractLinesFromDoc(document);
  }};
  const run = async () => {{
    try {{
      const titleLow = (document.title || '').toLowerCase();
      if (titleLow.includes('just a moment') || document.getElementById('challenge-running')) return;
      let songId = Number(CFG.songId || 0);
      let songUrl = String(CFG.songUrl || '');
      let songTitle = String(CFG.title || '');
      let songArtist = String(CFG.artist || '');
      if (!songId && CFG.query) {{
        const queries = [CFG.query, CFG.title].filter((q, idx, arr) => q && arr.indexOf(q) === idx);
        for (const q of queries) {{
          const sr = await fetch('/api/search/multi?per_page=5&q=' + encodeURIComponent(q), {{ credentials: 'include' }}).catch(() => null);
          if (!sr || !sr.ok) continue;
          const sj = await sr.json().catch(() => null);
          const sections = sj?.response?.sections || [];
          const hits = sections
            .filter((s) => s.type === 'song' || s.type === 'top_hit')
            .flatMap((s) => s.hits || [])
            .filter((h) => h.type === 'song' && h.result);
          const norm = (s) => String(s || '').toLowerCase().replace(/[^a-z0-9а-яё]+/gi, ' ').trim();
          const wantT = norm(CFG.title);
          const wantA = norm(CFG.artist);
          let best = null;
          let bestScore = -1;
          for (const h of hits) {{
            const r = h.result;
            let sc = 0;
            const rt = norm(r.title);
            const ra = norm(r.primary_artist?.name);
            if (wantT && rt === wantT) sc += 12;
            else if (wantT && (rt.includes(wantT) || wantT.includes(rt))) sc += 6;
            if (wantA && ra && (ra.includes(wantA) || wantA.includes(ra))) sc += 8;
            if (/translation|перевод|romanized/i.test(r.title || '')) sc -= 10;
            if (sc > bestScore) {{ bestScore = sc; best = r; }}
          }}
          if (best && bestScore >= 4) {{
            songId = Number(best.id || 0);
            songUrl = String(best.url || '');
            songTitle = String(best.title || songTitle);
            songArtist = String(best.primary_artist?.name || songArtist);
            break;
          }}
        }}
      }}
      if (!songId) {{
        await sendChunks({{ ok: true, status: 'not_found', lines: [], annotations: {{}}, about: '' }});
        return;
      }}
      const [songRes, refRes] = await Promise.all([
        fetch('/api/songs/' + songId + '?text_format=plain', {{ credentials: 'include' }}).catch(() => null),
        fetch('/api/referents?song_id=' + songId + '&text_format=dom,plain&per_page=50', {{ credentials: 'include' }}).catch(() => null),
      ]);
      let about = '';
      if (songRes && songRes.ok) {{
        const dj = await songRes.json().catch(() => null);
        const s = dj?.response?.song;
        if (s) {{
          songTitle = s.title || songTitle;
          songArtist = s.primary_artist?.name || songArtist;
          songUrl = s.url || songUrl;
          const desc = String(s.description?.plain || '').trim();
          if (desc && desc !== '?') about = desc;
        }}
      }}
      const annotations = {{}};
      if (refRes && refRes.ok) {{
        const rj = await refRes.json().catch(() => null);
        for (const r of (rj?.response?.referents || []).slice(0, 50)) {{
          const id = String(r.id || '');
          const ann = (r.annotations || [])[0];
          const body = String(ann?.body?.plain || '').trim();
          const rich = ann?.body?.dom ? domToSafeHtml(ann.body.dom) : {{ body_html: '', images: [] }};
          if (!id || (!body && !rich.body_html && !rich.images.length)) continue;
          annotations[id] = {{
            fragment: String(r.fragment || '').trim(),
            body: body.slice(0, 2200),
            body_html: rich.body_html.slice(0, 5500),
            images: rich.images,
            verified: Boolean(ann?.verified),
            votes: Number(ann?.votes_total || 0),
          }};
        }}
      }}
      let lines = [];
      const curNorm = location.href.split('?')[0].replace(/\/$/, '');
      const targetNorm = songUrl.split('?')[0].replace(/\/$/, '');
      if (songUrl && curNorm === targetNorm) {{
        lines = await waitForLyrics(4500);
      }}
      if (!lines.length && songUrl) {{
        const pathUrl = songUrl.replace(/^https:\/\/(?:www\.)?genius\.com/, '');
        const hr = await fetch(pathUrl, {{ credentials: 'include' }}).catch(() => null);
        if (hr && hr.ok) {{
          const html = await hr.text();
          const parsed = new DOMParser().parseFromString(html, 'text/html');
          lines = extractLinesFromDoc(parsed);
        }}
      }}
      await sendChunks({{
        ok: true,
        song_id: songId,
        title: songTitle,
        artist: songArtist,
        url: songUrl,
        about,
        lines,
        annotations,
      }});
    }} catch (err) {{
      await sendChunks({{ ok: false, error: String(err && err.message || err) }});
    }}
  }};
  if (document.readyState === 'complete' || document.readyState === 'interactive') {{
    setTimeout(run, 180);
  }} else {{
    window.addEventListener('DOMContentLoaded', () => setTimeout(run, 180), {{ once: true }});
  }}
}})();"#,
    );

    let chunks: Arc<parking_lot::Mutex<Vec<String>>> = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let chunks_cb = chunks.clone();
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let tx_slot = Arc::new(parking_lot::Mutex::new(Some(tx)));
    let tx_cb = tx_slot.clone();

    let win = WebviewWindowBuilder::new(&app, "genius-fetch", WebviewUrl::External(start_url))
        .title("YouMP3")
        .inner_size(900.0, 700.0)
        .decorations(false)
        .visible(false)
        .focused(false)
        .skip_taskbar(true)
        .initialization_script(&init_script)
        .on_navigation(move |nav_url| {
            if nav_url.host_str() == Some("genius-result.yoump3.invalid") {
                match nav_url.path() {
                    "/chunk" => {
                        let mut idx = 0usize;
                        let mut total = 1usize;
                        let mut data = String::new();
                        for (k, v) in nav_url.query_pairs() {
                            match k.as_ref() {
                                "i" => idx = v.parse().unwrap_or(0),
                                "n" => total = v.parse().unwrap_or(1).max(1),
                                "d" => data = v.into_owned(),
                                _ => {}
                            }
                        }
                        let mut buf = chunks_cb.lock();
                        if buf.len() < total {
                            buf.resize(total, String::new());
                        }
                        if idx < buf.len() {
                            buf[idx] = data;
                        }
                    }
                    "/done" => {
                        let joined = chunks_cb.lock().join("");
                        let decoded = urlencoding::decode(&joined)
                            .map(|s| s.into_owned())
                            .unwrap_or(joined);
                        if let Some(sender) = tx_cb.lock().take() {
                            let _ = sender.send(decoded);
                        }
                    }
                    _ => {}
                }
                return false;
            }
            nav_url.host_str().is_some_and(|h| {
                h == "genius.com"
                    || h.ends_with(".genius.com")
                    || h == "challenges.cloudflare.com"
                    || h.ends_with(".cloudflare.com")
            }) || nav_url.as_str() == "about:blank"
        })
        .build()
        .map_err(|e| e.to_string())?;

    let result = tokio::time::timeout(Duration::from_secs(24), rx).await;
    let _ = win.destroy();

    match result {
        Ok(Ok(raw)) => serde_json::from_str::<serde_json::Value>(&raw)
            .map_err(|_| "Не удалось разобрать ответ Genius".to_string()),
        Ok(Err(_)) => Err("Запрос к Genius был прерван".into()),
        Err(_) => Err("Превышено время ожидания Genius".into()),
    }
}

pub async fn flush_before_exit(window: &WebviewWindow, state: &DesktopState) {
    state.app_state.active().wait_for_maintenance().await;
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
/// to the WebView2 UI at ~20 Hz when active and visible, and pauses FFT/UI pushes when hidden or minimized.
pub fn spawn_audio_telemetry(app: AppHandle, state: Arc<DesktopState>) {
    tauri::async_runtime::spawn(async move {
        let mut last_active = false;
        let mut last_playing = false;
        let mut last_ended = false;
        let mut smtc_tick: u32 = 0;
        let mut epoch = state.app_state.active().profile_epoch.clone();

        loop {
            if state.closing.load(Ordering::Relaxed) {
                break;
            }
            let active = state.app_state.active();
            if epoch != active.profile_epoch {
                epoch = active.profile_epoch.clone();
                state.requests.lock().reset();
                state.audio.stop();
                state.smtc.stop();
                if let Some(main) = app.get_webview_window("main") {
                    let _ = main.eval("window.yoump3ProfileChanged?.()");
                }
            }
            let minimized = app
                .get_webview_window("main")
                .and_then(|w| w.is_minimized().ok())
                .unwrap_or(false);
            let hidden = minimized
                || state.in_tray.load(Ordering::Relaxed)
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
                50 // ~20 fps: smooth visualizer/slider/lyrics with ~40% lower CPU/IPC overhead
            } else {
                350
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

fn load_saved_window_bounds(downloads_dir: &std::path::Path) -> Option<WindowBounds> {
    let path = downloads_dir.join("window-bounds.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let b: WindowBounds = serde_json::from_str(&raw).ok()?;
    if !b.width.is_finite() || !b.height.is_finite() || !b.x.is_finite() || !b.y.is_finite() {
        return None;
    }
    if b.width < 760.0 || b.height < 640.0 || b.width > 7680.0 || b.height > 4320.0 {
        return None;
    }
    Some(b)
}

fn save_window_bounds_sync(downloads_dir: &std::path::Path, bounds: &WindowBounds) {
    let path = downloads_dir.join("window-bounds.json");
    if let Ok(text) = serde_json::to_string(bounds) {
        let tmp = downloads_dir.join("window-bounds.json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

fn compute_initial_window_geometry(
    app: &AppHandle,
    saved: Option<&WindowBounds>,
) -> (f64, f64, Option<(f64, f64)>, bool) {
    // Default logical size from primary monitor work area (scaled by DPI)
    let (mut def_w, mut def_h) = (1280.0_f64, 800.0_f64);
    if let Ok(Some(mon)) = app.primary_monitor() {
        let scale = mon.scale_factor().max(0.5);
        let work = mon.work_area();
        let work_w = (work.size.width as f64) / scale;
        let work_h = (work.size.height as f64) / scale;
        def_w = (work_w * 0.88).min(1320.0).max(760.0).min(work_w);
        def_h = (work_h * 0.88).min(840.0).max(640.0).min(work_h);
    }

    let Some(b) = saved else {
        return (def_w, def_h, None, false);
    };

    // Verify saved position intersects at least one available monitor work area
    let monitors = app.available_monitors().unwrap_or_default();
    let cx = b.x + b.width * 0.5;
    let cy = b.y + b.height * 0.5;
    let mut matched_mon = None;
    for mon in &monitors {
        let scale = mon.scale_factor().max(0.5);
        let work = mon.work_area();
        let left = (work.position.x as f64) / scale;
        let top = (work.position.y as f64) / scale;
        let right = left + (work.size.width as f64) / scale;
        let bottom = top + (work.size.height as f64) / scale;
        if cx >= left && cx <= right && cy >= top && cy <= bottom {
            matched_mon = Some((left, top, right - left, bottom - top));
            break;
        }
    }

    if let Some((left, top, mw, mh)) = matched_mon {
        let w = b.width.min(mw).max(760.0);
        let h = b.height.min(mh).max(640.0);
        let x = b.x.clamp(left, (left + mw - w).max(left));
        let y = b.y.clamp(top, (top + mh - h).max(top));
        (w, h, Some((x, y)), b.maximized)
    } else {
        (def_w, def_h, None, b.maximized)
    }
}

pub fn create_main_window(
    app: &AppHandle,
    desktop_state: Arc<DesktopState>,
) -> tauri::Result<WebviewWindow> {
    let url = Url::parse(&desktop_state.origin).expect("valid local origin");
    let origin_guard = desktop_state.origin.clone();
    let saved_bounds = load_saved_window_bounds(&desktop_state.app_state.active().downloads_dir);
    let (init_w, init_h, init_pos, init_max) =
        compute_initial_window_geometry(app, saved_bounds.as_ref());
    if let Some(b) = saved_bounds {
        *desktop_state.window_bounds.lock() = Some(b);
    }

    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
        .title("YouMP3")
        .inner_size(init_w, init_h)
        .min_inner_size(760.0, 640.0)
        .decorations(false)
        .disable_drag_drop_handler()
        .background_color(tauri::window::Color(11, 11, 11, 255))
        .visible(false)
        .initialization_script(desktop_state.bridge.script(&desktop_state.origin))
        .on_navigation(move |nav_url| {
            nav_url.as_str() == "about:blank"
                || nav_url.origin().ascii_serialization() == origin_guard
        });
    if let Some((x, y)) = init_pos {
        builder = builder.position(x, y);
    } else {
        builder = builder.center();
    }
    let win = builder.build()?;
    if init_max {
        let _ = win.maximize();
    }

    setup_smtc(&win, app, &desktop_state);
    let ready = setup_tray(app, desktop_state.clone()).is_ok();
    desktop_state.tray_ready.store(ready,Ordering::SeqCst);
    if !desktop_state.tray_path.exists(){
        let _=std::fs::write(&desktop_state.tray_path,if desktop_state.minimize_to_tray.load(Ordering::SeqCst){"tray"}else{"exit"});
    }
    spawn_audio_telemetry(app.clone(), desktop_state.clone());

    let win_clone = win.clone();
    let state_clone = desktop_state.clone();
    let app_close = app.clone();
    let last_max = Arc::new(AtomicBool::new(init_max));
    let last_max_clone = last_max.clone();

    let capture_bounds = |w: &WebviewWindow, st: &DesktopState| {
        if w.is_minimized().unwrap_or(false) {
            return;
        }
        let is_max = w.is_maximized().unwrap_or(false);
        let mut guard = st.window_bounds.lock();
        if is_max {
            if let Some(ref mut prev) = *guard {
                prev.maximized = true;
            }
            return;
        }
        let scale = w.scale_factor().unwrap_or(1.0).max(0.5);
        if let (Ok(size), Ok(pos)) = (w.inner_size(), w.outer_position()) {
            let lw = (size.width as f64) / scale;
            let lh = (size.height as f64) / scale;
            if lw >= 760.0 && lh >= 640.0 {
                *guard = Some(WindowBounds {
                    width: lw.round(),
                    height: lh.round(),
                    x: ((pos.x as f64) / scale).round(),
                    y: ((pos.y as f64) / scale).round(),
                    maximized: false,
                });
            }
        }
    };

    win.on_window_event(move |event| match event {
        WindowEvent::Resized(_) => {
            capture_bounds(&win_clone, &state_clone);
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
        WindowEvent::Moved(_) => {
            capture_bounds(&win_clone, &state_clone);
        }
        WindowEvent::CloseRequested { api, .. } => {
            capture_bounds(&win_clone, &state_clone);
            if let Some(ref b) = *state_clone.window_bounds.lock() {
                save_window_bounds_sync(&state_clone.app_state.active().downloads_dir, b);
            }
            if state_clone.closing.load(Ordering::SeqCst) {
                return;
            }
            api.prevent_close();
            if state_clone.tray_ready.load(Ordering::SeqCst) && state_clone.minimize_to_tray.load(Ordering::SeqCst) {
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
