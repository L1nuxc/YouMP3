#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::Notify;
use yoump3_lib::audio::smtc::SmtcController;
use yoump3_lib::audio::NativeAudioEngine;
use yoump3_lib::desktop::{self, updater::UpdaterManager, DesktopState};
use yoump3_lib::server::start_server_with_routes;
use yoump3_lib::services::jobs::pump_jobs;
use yoump3_lib::{resolve_default_config, AppState};

fn main() {
    #[cfg(windows)]
    {
        if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
            std::env::set_var(
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                "--renderer-process-limit=2 --disk-cache-size=67108864 --js-flags=--max-old-space-size=256 --disable-features=msWebOOUI,msEdgeOnRamp",
            );
        }
    }
    let version = env!("CARGO_PKG_VERSION").to_string();
    let is_packaged = !cfg!(debug_assertions);

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(st) = app.try_state::<Arc<DesktopState>>() {
                desktop::show_main_from_tray(app, &st);
                return;
            }
            if let Some(main) = app.get_webview_window("main") {
                if main.is_visible().unwrap_or(false) {
                    let _ = main.unminimize();
                    let _ = main.show();
                    let _ = main.set_focus();
                    return;
                }
            }
            if let Some(splash) = app.get_webview_window("splash") {
                let _ = splash.show();
                let _ = splash.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            let handle = app.handle().clone();
            let _ = desktop::create_splash_window(&handle, &version);

            let resource_dir = app.path().resource_dir().ok();
            let cfg = resolve_default_config(resource_dir);

            let tray_path = cfg.downloads_dir.join("close-behavior");
            let tray = std::fs::read_to_string(&tray_path).map(|v|v=="tray")
                .unwrap_or_else(|_|!cfg.downloads_dir.join("library-owner.json").exists() && !cfg.downloads_dir.join("music.db").exists());
            let bridge = desktop::bridge::Bridge::new();
            let routes = bridge.routes(handle.clone());
            let (app_state, port) = tauri::async_runtime::block_on(async move {
                let st = AppState::init(cfg).await?;
                let (port, _srv) = start_server_with_routes(st.clone(), 0, routes).await?;
                pump_jobs(st.clone());
                Ok::<_, anyhow::Error>((st, port))
            })?;

            let origin = format!("http://127.0.0.1:{port}");
            let updater = UpdaterManager::new(version.clone(), is_packaged);
            let audio = NativeAudioEngine::new();
            let smtc = Arc::new(SmtcController::new_inactive());
            let desktop_state = Arc::new(DesktopState {
                bridge,
                requests: Default::default(),
                app_state,
                port,
                origin,
                updater: updater.clone(),
                audio,
                smtc,
                revealed: AtomicBool::new(false),
                closing: AtomicBool::new(false),
                close_requested: AtomicBool::new(false),
                in_tray: AtomicBool::new(false),
                webview_unloaded: AtomicBool::new(false),
                minimize_to_tray: AtomicBool::new(tray),
                tray_ready: AtomicBool::new(false),
                tray_path,
                flush_notify: Arc::new(Notify::new()),
                genius_lock: Arc::new(tokio::sync::Mutex::new(())),
                window_bounds: parking_lot::Mutex::new(None),
            });

            app.manage(desktop_state.clone());
            desktop::create_main_window(&handle, desktop_state)?;

            if is_packaged {
                let h_upd = handle.clone();
                let u_mgr = updater;
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                    let _ = u_mgr.check(&h_upd).await;
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(7200)).await;
                        let _ = u_mgr.check(&h_upd).await;
                    }
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            desktop::reveal_main_window,
            desktop::confirm_exit_flush,
            desktop::window_start_dragging,
            desktop::window_set_zoom,
            desktop::window_control,
            desktop::window_hide_to_tray,
            desktop::window_set_minimize_to_tray,
            desktop::native_audio_capabilities,
            desktop::native_audio_play,
            desktop::native_audio_preload,
            desktop::native_audio_crossfade,
            desktop::native_audio_pause,
            desktop::native_audio_resume,
            desktop::native_audio_stop,
            desktop::native_audio_seek,
            desktop::native_audio_set_volume,
            desktop::native_audio_set_crossfade,
            desktop::native_audio_state,
            desktop::updates_state,
            desktop::updates_check,
            desktop::updates_download,
            desktop::updates_install,
            desktop::choose_folder,
            desktop::clipboard_read,
            desktop::clipboard_write,
            desktop::show_file,
            desktop::export_tracks,
            desktop::backup_create,
            desktop::backup_restore,
            desktop::open_auth_url,
            desktop::open_source,
            desktop::fetch_genius_page,
        ])
        .build(tauri::generate_context!())
        .expect("error while building YouMP3")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event {
                if let Some(st) = app_handle.try_state::<Arc<DesktopState>>() {
                    st.audio.shutdown();
                    st.smtc.stop();
                    st.app_state.shutdown();
                }
            }
        });
}
