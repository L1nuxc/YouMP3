use parking_lot::Mutex;
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::time::Duration;

/// Windows SMTC (System Media Transport Controls) wrapper using `souvlaki`.
/// Exposes hardware media keys (Play/Pause/Next/Prev/Seek) and OS media overlay even
/// when the WebView2 window is hidden or unloaded in the system tray.
pub struct SmtcController {
    controls: Mutex<Option<MediaControls>>,
}

impl SmtcController {
    pub fn new_inactive() -> Self {
        Self {
            controls: Mutex::new(None),
        }
    }

    /// Initialize SMTC attached to the given raw Win32 `HWND` (or default platform config).
    pub fn init<F>(&self, hwnd_raw: Option<*mut std::ffi::c_void>, on_event: F)
    where
        F: Fn(MediaControlEvent) + Send + 'static,
    {
        let config = PlatformConfig {
            dbus_name: "yoump3",
            display_name: "YouMP3",
            hwnd: hwnd_raw,
        };
        match MediaControls::new(config) {
            Ok(mut ctrl) => {
                if ctrl.attach(on_event).is_ok() {
                    let _ = ctrl.set_playback(MediaPlayback::Stopped);
                    *self.controls.lock() = Some(ctrl);
                }
            }
            Err(_) => {
                // Headless or unsupported OS session; keep inactive gracefully
            }
        }
    }

    pub fn update_metadata(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        cover_url: Option<&str>,
        duration_sec: f64,
    ) {
        let mut guard = self.controls.lock();
        let Some(ctrl) = guard.as_mut() else {
            return;
        };
        let duration = if duration_sec.is_finite() && duration_sec > 0.0 {
            Some(Duration::from_secs_f64(duration_sec))
        } else {
            None
        };
        let clean_cover = cover_url.filter(|u| u.starts_with("http://") || u.starts_with("https://"));
        let _ = ctrl.set_metadata(MediaMetadata {
            title: Some(title),
            artist: if artist.is_empty() { None } else { Some(artist) },
            album: if album.is_empty() { None } else { Some(album) },
            cover_url: clean_cover,
            duration,
        });
    }

    pub fn update_playback(&self, playing: bool, position_sec: f64, has_track: bool) {
        let mut guard = self.controls.lock();
        let Some(ctrl) = guard.as_mut() else {
            return;
        };
        if !has_track {
            let _ = ctrl.set_playback(MediaPlayback::Stopped);
            return;
        }
        let progress = if position_sec.is_finite() && position_sec >= 0.0 {
            Some(MediaPosition(Duration::from_secs_f64(position_sec)))
        } else {
            None
        };
        let state = if playing {
            MediaPlayback::Playing { progress }
        } else {
            MediaPlayback::Paused { progress }
        };
        let _ = ctrl.set_playback(state);
    }

    pub fn stop(&self) {
        let mut guard = self.controls.lock();
        if let Some(ctrl) = guard.as_mut() {
            let _ = ctrl.set_playback(MediaPlayback::Stopped);
        }
    }
}
