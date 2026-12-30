use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::AppHandle;
use tauri_plugin_updater::UpdaterExt;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateState {
    pub status: String,
    pub version: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
}

pub struct UpdaterManager {
    is_packaged: bool,
    state: Mutex<UpdateState>,
    busy: Mutex<bool>,
    downloaded_bytes: Mutex<Option<Vec<u8>>>,
    pending_update: tokio::sync::Mutex<Option<tauri_plugin_updater::Update>>,
}

impl UpdaterManager {
    pub fn new(version: String, is_packaged: bool) -> Arc<Self> {
        let state = UpdateState {
            status: if is_packaged {
                "idle".to_string()
            } else {
                "development".to_string()
            },
            version,
            message: if is_packaged {
                String::new()
            } else {
                "Обновления доступны в установленном приложении.".to_string()
            },
            next: None,
            notes: None,
            percent: None,
        };
        Arc::new(Self {
            is_packaged,
            state: Mutex::new(state),
            busy: Mutex::new(false),
            downloaded_bytes: Mutex::new(None),
            pending_update: tokio::sync::Mutex::new(None),
        })
    }

    pub fn get_state(&self) -> UpdateState {
        self.state.lock().clone()
    }

    pub async fn check(&self, app: &AppHandle) -> UpdateState {
        if !self.is_packaged {
            return self.get_state();
        }
        {
            let st = self.state.lock();
            if st.status == "downloading" || st.status == "ready" {
                return st.clone();
            }
        }
        {
            let mut busy = self.busy.lock();
            if *busy {
                return self.get_state();
            }
            *busy = true;
        }
        {
            let mut st = self.state.lock();
            st.status = "checking".to_string();
            st.next = None;
            st.notes = None;
            st.message = "Проверяем обновления…".to_string();
            st.percent = Some(0);
        }

        let result = async {
            let updater = app.updater()?;
            updater.check().await
        }
        .await;

        match result {
            Ok(Some(update)) => {
                let next_ver = update.version.clone();
                let notes = update.body.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(1200).collect());
                *self.pending_update.lock().await = Some(update);
                let mut st = self.state.lock();
                st.status = "available".to_string();
                st.next = Some(next_ver.clone());
                st.notes = notes;
                st.message = format!("Доступна версия {}.", next_ver);
            }
            Ok(None) => {
                let mut st = self.state.lock();
                st.status = "current".to_string();
                st.message = "Установлена последняя версия.".to_string();
            }
            Err(_) => {
                let mut st = self.state.lock();
                st.status = "error".to_string();
                st.message =
                    "Обновление недоступно. Проверьте интернет и повторите попытку.".to_string();
            }
        }
        *self.busy.lock() = false;
        self.get_state()
    }

    pub async fn download(&self) -> UpdateState {
        if !self.is_packaged {
            return self.get_state();
        }
        {
            let st = self.state.lock();
            if st.status != "available" {
                return st.clone();
            }
        }
        {
            let mut busy = self.busy.lock();
            if *busy {
                return self.get_state();
            }
            *busy = true;
        }
        {
            let mut st = self.state.lock();
            st.status = "downloading".to_string();
            st.message = "Скачиваем обновление…".to_string();
            st.percent = Some(0);
        }

        let guard = self.pending_update.lock().await;
        if let Some(update) = guard.as_ref() {
            let next_ver = update.version.clone();
            let mut downloaded: u64 = 0;
            let res = update
                .download(
                    |chunk_len, total| {
                        downloaded += chunk_len as u64;
                        if let Some(t) = total {
                            if t > 0 {
                                let pct = ((downloaded as f64 / t as f64) * 100.0).round() as u8;
                                let mut st = self.state.lock();
                                st.percent = Some(pct.min(100));
                            }
                        }
                    },
                    || {},
                )
                .await;
            match res {
                Ok(bytes) => {
                    *self.downloaded_bytes.lock() = Some(bytes);
                    let mut st = self.state.lock();
                    st.status = "ready".to_string();
                    st.next = Some(next_ver);
                    st.percent = Some(100);
                    st.message = "Обновление скачано. Можно установить и перезапустить.".to_string();
                }
                Err(_) => {
                    let mut st = self.state.lock();
                    st.status = "available".to_string();
                    st.message = "Скачать не удалось. Попробуйте ещё раз.".to_string();
                }
            }
        }
        *self.busy.lock() = false;
        self.get_state()
    }

    pub async fn install(&self, app: &AppHandle, is_busy: bool) -> serde_json::Value {
        if !self.is_packaged || self.state.lock().status != "ready" {
            return serde_json::json!({ "error": "Сначала скачайте обновление." });
        }
        if is_busy {
            return serde_json::json!({ "error": "Дождитесь завершения задач и анализа." });
        }
        let update = self.pending_update.lock().await;
        let bytes = self.downloaded_bytes.lock().take();
        if let (Some(u), Some(b)) = (update.as_ref(), bytes) {
            if let Err(e) = u.install(&b) {
                // A failed launch of the installer must not consume the verified payload.
                *self.downloaded_bytes.lock() = Some(b);
                return serde_json::json!({ "error": e.to_string() });
            }
            app.restart();
        }
        let mut st = self.state.lock();
        st.status = "error".into();
        st.message = "Файл обновления недоступен. Проверьте обновления ещё раз.".into();
        serde_json::json!({ "error": st.message })
    }
}
