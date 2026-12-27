pub mod audio;
pub mod db;
pub mod desktop;
pub mod models;
pub mod server;
pub mod services;
pub mod storage;
pub mod utils;

use crate::db::backup::{export_collections, import_collections};
use crate::db::MusicDb;
use crate::models::{CatalogMeta, Job, Preferences, Settings};
use crate::services::catalog::CatalogService;
use crate::services::firebase_sync::FirebaseSync;
use crate::services::jobs::{pump_jobs, terminate_pid};
use crate::services::resolver::AudioResolver;
use crate::services::search::SearchResultItem;
use crate::services::{
    build_http_client_with_proxy, build_media_client_with_proxy, build_no_redirect_client_with_proxy,
};
use crate::storage::{atomic_json, backup_library, read_json, restore_library, valid_job, valid_preferences};
use crate::utils::media::safe_name;
use crate::utils::now_ms;
use crate::utils::options::validate;
use anyhow::{anyhow, Result};
use dashmap::{DashMap, DashSet};
use once_cell::sync::Lazy;
use parking_lot::{Mutex, RwLock};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;
use tokio::fs;
use uuid::Uuid;

static UUID_DIR_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$").unwrap());
static ORPHAN_AUDIO_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(audio|edited-[a-f0-9-]+)\.(mp3|wav|flac|m4a|opus|ogg)$").unwrap()
});

pub struct ProfileState {
    pub db: Arc<MusicDb>,
    pub resolver: Arc<AudioResolver>,
}

pub struct SearchTaskState {
    pub id: String,
    pub key: String,
    pub status: String,
    pub created: i64,
    pub items: Vec<SearchResultItem>,
    pub error: Option<String>,
}

pub struct AppConfig {
    pub root_dir: PathBuf,
    pub downloads_dir: PathBuf,
    pub exports_dir: String,
    pub ytdlp: PathBuf,
    pub ffmpeg: PathBuf,
    pub search_plugins_dir: Option<PathBuf>,
}

pub struct AppState {
    pub root_dir: PathBuf,
    pub downloads_dir: PathBuf,
    pub ytdlp: PathBuf,
    pub ffmpeg: PathBuf,
    pub search_plugins_dir: Option<PathBuf>,
    pub port: AtomicU16,
    pub http_client: reqwest::Client,
    pub no_redirect_client: reqwest::Client,
    pub settings: RwLock<Settings>,
    pub preferences: RwLock<Preferences>,
    pub jobs: RwLock<HashMap<String, Job>>,
    pub legacy_listener_jobs: HashSet<String>,
    pub jobs_cache: DashMap<u8, (String, String)>,
    pub warnings: Mutex<Vec<String>>,
    pub catalog: Arc<CatalogService>,
    pub listener: ProfileState,
    pub studio: ProfileState,
    pub firebase_sync: Arc<FirebaseSync>,
    pub waves: DashMap<String, Value>,
    pub descriptions: DashMap<String, Value>,
    pub searches: DashMap<String, SearchTaskState>,
    pub cover_cache: DashMap<String, (String, axum::body::Bytes)>,
    pub active_pids: DashSet<u32>,
    pub job_pids: DashMap<String, u32>,
    pub working: AtomicBool,
    pub analyzing: AtomicBool,
    pub in_maintenance: AtomicBool,
    pub maintenance_lock: tokio::sync::Mutex<()>,
    health_cache: Mutex<Option<Value>>,
}

impl AppState {
    pub async fn init(cfg: AppConfig) -> Result<Arc<Self>> {
        fs::create_dir_all(&cfg.downloads_dir).await?;
        let warnings = Mutex::new(Vec::new());

        let settings_path = cfg.downloads_dir.join("settings.json");
        let prefs_path = cfg.downloads_dir.join("preferences.json");
        let index_path = cfg.downloads_dir.join("library.json");

        let default_settings = Settings {
            metadata: true,
            cover: true,
            folder: cfg.exports_dir.clone(),
            proxy: None,
        };
        let loaded_settings: Settings = read_json(
            &settings_path,
            default_settings,
            |_| true,
            &warnings,
        )
        .await;
        let loaded_prefs: Preferences = read_json(
            &prefs_path,
            HashMap::new(),
            valid_preferences,
            &warnings,
        )
        .await;
        let stored_jobs: Vec<Job> = read_json(
            &index_path,
            Vec::new(),
            |v: &Vec<Job>| v.iter().all(valid_job),
            &warnings,
        )
        .await;

        let mut startup_dirty = false;
        let mut jobs_map = HashMap::new();
        for mut j in stored_jobs {
            if !matches!(j.status.as_str(), "done" | "error" | "canceled") {
                j.status = "queued".into();
                j.interrupted = Some(true);
                j.error = None;
                startup_dirty = true;
            }
            if j.editing.unwrap_or(false) {
                startup_dirty = true;
            }
            j.editing = Some(false);
            if j.analysis_status.as_deref() == Some("running") {
                j.analysis_status = Some("idle".into());
                startup_dirty = true;
            }
            jobs_map.insert(j.id.clone(), j);
        }

        // Recover orphaned UUID folders containing audio files
        if let Ok(mut rd) = fs::read_dir(&cfg.downloads_dir).await {
            while let Ok(Some(entry)) = rd.next_entry().await {
                if let Ok(ft) = entry.file_type().await {
                    if !ft.is_dir() {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().to_string();
                    if UUID_DIR_RE.is_match(&name) && !jobs_map.contains_key(&name) {
                        if let Ok(mut sub) = fs::read_dir(entry.path()).await {
                            while let Ok(Some(fe)) = sub.next_entry().await {
                                let fname = fe.file_name().to_string_lossy().to_string();
                                if ORPHAN_AUDIO_RE.is_match(&fname) {
                                    if let Ok(meta) = fe.metadata().await {
                                        let fmt = Path::new(&fname)
                                            .extension()
                                            .and_then(|s| s.to_str())
                                            .unwrap_or("mp3")
                                            .to_string();
                                        let created = meta
                                            .created()
                                            .or_else(|_| meta.modified())
                                            .ok()
                                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                            .map(|d| d.as_millis() as i64)
                                            .unwrap_or_else(now_ms);
                                        jobs_map.insert(
                                            name.clone(),
                                            Job {
                                                id: name.clone(),
                                                title: "Ранее скачанное аудио".into(),
                                                format: fmt,
                                                file: Some(fname),
                                                status: "done".into(),
                                                progress: 100.0,
                                                size: Some(meta.len()),
                                                created,
                                                service: "archive".into(),
                                                ..Default::default()
                                            },
                                        );
                                        startup_dirty = true;
                                    }
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }

        if startup_dirty {
            let list: Vec<&Job> = jobs_map.values().collect();
            let _ = atomic_json(&index_path, &list).await;
        }

        let manual_proxy = loaded_settings.proxy.as_deref();
        let http_client = build_http_client_with_proxy(manual_proxy);
        let no_redirect_client = build_no_redirect_client_with_proxy(manual_proxy);
        let media_client = build_media_client_with_proxy(manual_proxy);
        let catalog = CatalogService::new(http_client.clone());

        let listener_db = Arc::new(MusicDb::open(&cfg.downloads_dir, "listener")?);
        let studio_db = Arc::new(MusicDb::open(&cfg.downloads_dir, "studio")?);
        let legacy_listener_jobs = listener_db.linked_job_ids();

        let listener_resolver = AudioResolver::new(
            listener_db.clone(),
            true,
            cfg.downloads_dir.join("audio-cache"),
            cfg.ytdlp.clone(),
            cfg.ffmpeg.clone(),
            http_client.clone(),
            media_client.clone(),
            no_redirect_client.clone(),
        );
        let studio_resolver = AudioResolver::new(
            studio_db.clone(),
            false,
            cfg.downloads_dir.join("audio-cache-studio"),
            cfg.ytdlp.clone(),
            cfg.ffmpeg.clone(),
            http_client.clone(),
            media_client,
            no_redirect_client.clone(),
        );

        // Kick off non-blocking connection + SoundCloud client_id warmup on startup
        listener_resolver.spawn_startup_warmup();

        let firebase_sync =
            FirebaseSync::new(&cfg.downloads_dir, listener_db.clone(), http_client.clone());

        Ok(Arc::new(Self {
            root_dir: cfg.root_dir,
            downloads_dir: cfg.downloads_dir,
            ytdlp: cfg.ytdlp,
            ffmpeg: cfg.ffmpeg,
            search_plugins_dir: cfg.search_plugins_dir,
            port: AtomicU16::new(0),
            http_client,
            no_redirect_client,
            settings: RwLock::new(loaded_settings),
            preferences: RwLock::new(loaded_prefs),
            jobs: RwLock::new(jobs_map),
            legacy_listener_jobs,
            jobs_cache: DashMap::new(),
            warnings,
            catalog,
            listener: ProfileState {
                db: listener_db,
                resolver: listener_resolver,
            },
            studio: ProfileState {
                db: studio_db,
                resolver: studio_resolver,
            },
            firebase_sync,
            waves: DashMap::new(),
            descriptions: DashMap::new(),
            searches: DashMap::new(),
            cover_cache: DashMap::new(),
            active_pids: DashSet::new(),
            job_pids: DashMap::new(),
            working: AtomicBool::new(false),
            analyzing: AtomicBool::new(false),
            in_maintenance: AtomicBool::new(false),
            maintenance_lock: tokio::sync::Mutex::new(()),
            health_cache: Mutex::new(None),
        }))
    }

    pub fn job_mode<'a>(&self, job: &'a Job) -> &'a str {
        if let Some(m) = job.library_mode.as_deref() {
            m
        } else if self.legacy_listener_jobs.contains(&job.id) {
            "listener"
        } else {
            "studio"
        }
    }

    pub fn invalidate_jobs_cache(&self) {
        self.jobs_cache.clear();
    }

    pub async fn persist_jobs(&self) -> Result<()> {
        self.invalidate_jobs_cache();
        let snapshot: Vec<Job> = self.jobs.read().values().cloned().collect();
        atomic_json(&self.downloads_dir.join("library.json"), &snapshot).await
    }

    pub async fn set_folder(&self, folder: String) -> Result<Settings> {
        let updated = {
            let mut s = self.settings.write();
            s.folder = folder;
            s.clone()
        };
        atomic_json(&self.downloads_dir.join("settings.json"), &updated).await?;
        Ok(updated)
    }

    pub fn is_busy(&self) -> bool {
        if self.in_maintenance.load(Ordering::SeqCst) || self.analyzing.load(Ordering::SeqCst) {
            return true;
        }
        let map = self.jobs.read();
        map.values().any(|j| {
            j.editing.unwrap_or(false)
                || !matches!(j.status.as_str(), "done" | "error" | "canceled")
        })
    }

    pub async fn wait_for_maintenance(&self) {
        let _guard = self.maintenance_lock.lock().await;
    }

    pub fn file_for(&self, id: &str) -> Result<PathBuf> {
        let map = self.jobs.read();
        let j = map
            .get(id)
            .ok_or_else(|| anyhow!("Файл не найден."))?;
        if j.deleted_at.is_some() || j.status != "done" {
            return Err(anyhow!("Файл не найден."));
        }
        let file = j
            .file
            .as_deref()
            .ok_or_else(|| anyhow!("Файл не найден."))?;
        Ok(self.downloads_dir.join(&j.id).join(file))
    }

    pub async fn export_to(&self, ids: &[String], folder: &Path) -> Result<usize> {
        if ids.len() > 1000 {
            return Err(anyhow!("Выберите до 1000 треков."));
        }
        let mut seen = HashSet::new();
        let mut count = 0usize;
        for id in ids {
            if !seen.insert(id.as_str()) {
                continue;
            }
            let job_opt = self.jobs.read().get(id).cloned();
            let Some(j) = job_opt else {
                continue;
            };
            if j.deleted_at.is_some() || j.status != "done" {
                continue;
            }
            let src = self.file_for(id)?;
            let display = match j.artist.as_deref().filter(|s| !s.is_empty()) {
                Some(art) => format!("{art} — {}", j.track.as_deref().unwrap_or(&j.title)),
                None => j.title.clone(),
            };
            let name = safe_name(&display, &j.format);
            let short = &id[..8.min(id.len())];
            let mut saved = false;
            for n in 0..1000u32 {
                let fname = if n == 0 {
                    name.clone()
                } else {
                    format!("{short}-{n} — {name}")
                };
                let target = folder.join(fname);
                if target.exists() {
                    continue;
                }
                fs::copy(&src, &target).await?;
                saved = true;
                break;
            }
            if !saved {
                return Err(anyhow!("Не удалось выбрать свободное имя файла."));
            }
            count += 1;
        }
        Ok(count)
    }

    pub async fn backup_to(&self, folder: &Path) -> Result<PathBuf> {
        if self.is_busy() {
            return Err(anyhow!("Дождитесь завершения задач."));
        }
        let _guard = self.maintenance_lock.lock().await;
        self.in_maintenance.store(true, Ordering::SeqCst);
        let res = async {
            let files: Vec<Job> = self
                .jobs
                .read()
                .values()
                .map(|j| {
                    let mut c = j.clone();
                    c.library_mode = Some(self.job_mode(j).to_string());
                    c
                })
                .collect();
            let prefs = self.preferences.read().clone();
            let collections = export_collections(&self.listener.db, &self.studio.db)?;
            backup_library(
                &self.downloads_dir,
                folder,
                &files,
                &prefs,
                Some(collections),
            )
            .await
        }
        .await;
        self.in_maintenance.store(false, Ordering::SeqCst);
        res
    }

    pub async fn restore_from(&self, folder: &Path) -> Result<(usize, usize)> {
        if self.is_busy() {
            return Err(anyhow!("Дождитесь завершения задач."));
        }
        let _guard = self.maintenance_lock.lock().await;
        self.in_maintenance.store(true, Ordering::SeqCst);
        let res = async {
            let existing = self.jobs.read().clone();
            let restored = restore_library(&self.downloads_dir, folder, &existing).await?;
            let count = restored.jobs.len() + restored.repaired.len();
            {
                let mut map = self.jobs.write();
                for j in restored.jobs {
                    map.insert(j.id.clone(), j);
                }
                for r in restored.repaired {
                    if let Some(ex) = map.get_mut(&r.id) {
                        ex.file = Some(r.file);
                        ex.size = Some(r.size);
                        ex.cover = Some(r.cover);
                        ex.missing = Some(false);
                    }
                }
            }
            if valid_preferences(&restored.preferences) && !restored.preferences.is_empty() {
                *self.preferences.write() = restored.preferences.clone();
                atomic_json(
                    &self.downloads_dir.join("preferences.json"),
                    &restored.preferences,
                )
                .await?;
            }
            self.persist_jobs().await?;
            let jobs_snap = self.jobs.read().clone();
            let collections = import_collections(
                restored.music.as_ref(),
                &self.listener.db,
                &self.studio.db,
                |id, mode| {
                    jobs_snap
                        .get(id)
                        .map(|j| {
                            self.job_mode(j) == mode
                                && j.status == "done"
                                && j.deleted_at.is_none()
                                && !j.missing.unwrap_or(false)
                        })
                        .unwrap_or(false)
                },
            )?;
            Ok((count, collections))
        }
        .await;
        self.in_maintenance.store(false, Ordering::SeqCst);
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn enqueue_catalog_download(
        self: &Arc<Self>,
        mode: &str,
        url: &str,
        service: &str,
        format: &str,
        quality: &str,
        title: Option<String>,
        artist: Option<String>,
        album: Option<String>,
        cover_url: Option<String>,
    ) -> Result<(String, bool)> {
        let opts = validate(url, Some(service), format, quality).map_err(|e| anyhow!(e))?;
        let dup_id = self
            .jobs
            .read()
            .values()
            .find(|j| {
                self.job_mode(j) == mode
                    && j.url.as_deref() == Some(opts.url.as_str())
                    && j.format == opts.format
                    && j.quality.as_deref() == Some(opts.quality.as_str())
                    && !j.missing.unwrap_or(false)
                    && j.deleted_at.is_none()
                    && !matches!(j.status.as_str(), "error" | "canceled")
            })
            .map(|j| j.id.clone());
        if let Some(id) = dup_id {
            return Ok((id, true));
        }

        let catalog_meta =
            if title.is_some() || artist.is_some() || album.is_some() || cover_url.is_some() {
                Some(CatalogMeta {
                    title: title
                        .as_deref()
                        .unwrap_or("")
                        .chars()
                        .take(500)
                        .collect(),
                    artist: artist
                        .as_deref()
                        .unwrap_or("")
                        .chars()
                        .take(200)
                        .collect(),
                    album: album
                        .as_deref()
                        .unwrap_or("")
                        .chars()
                        .take(200)
                        .collect(),
                    cover_url: cover_url
                        .as_deref()
                        .unwrap_or("")
                        .chars()
                        .take(1000)
                        .collect(),
                })
            } else {
                None
            };

        let id = Uuid::new_v4().to_string();
        let job = Job {
            id: id.clone(),
            url: Some(opts.url),
            service: opts.service,
            format: opts.format,
            quality: Some(opts.quality),
            library_mode: Some(mode.to_string()),
            title: title
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Ожидает загрузки".into()),
            track: title,
            artist,
            album,
            catalog_meta,
            status: "queued".into(),
            progress: 0.0,
            created: now_ms(),
            settings: Some(self.settings.read().clone()),
            ..Default::default()
        };
        self.jobs.write().insert(id.clone(), job);
        self.persist_jobs().await?;
        pump_jobs(Arc::clone(self));
        Ok((id, false))
    }

    pub async fn get_health(&self) -> Value {
        if let Some(cached) = self.health_cache.lock().clone() {
            if cached.get("ready").and_then(|v| v.as_bool()).unwrap_or(false) {
                return cached;
            }
        }
        let check = |bin: &Path, arg: &str| {
            let p = bin.to_path_buf();
            let a = arg.to_string();
            async move {
                if p.components().count() > 1 {
                    return fs::metadata(&p)
                        .await
                        .map(|m| m.is_file() && m.len() > 0)
                        .unwrap_or(false);
                }
                let mut cmd = tokio::process::Command::new(&p);
                #[cfg(windows)]
                {
                    cmd.creation_flags(0x08000000);
                }
                cmd.arg(a)
                    .output()
                    .await
                    .map(|o| o.status.success())
                    .unwrap_or(false)
            }
        };
        let (ytdlp_ok, ffmpeg_ok) = tokio::join!(
            check(&self.ytdlp, "--version"),
            check(&self.ffmpeg, "-version")
        );
        let res = json!({
            "ready": ytdlp_ok && ffmpeg_ok,
            "ytdlp": ytdlp_ok,
            "ffmpeg": ffmpeg_ok,
        });
        if ytdlp_ok && ffmpeg_ok {
            *self.health_cache.lock() = Some(res.clone());
        }
        res
    }

    pub fn shutdown(&self) {
        self.firebase_sync.stop_timers();
        self.listener.resolver.close();
        self.studio.resolver.close();
        for pid in self.active_pids.iter() {
            terminate_pid(*pid);
        }
        self.active_pids.clear();
    }
}

pub fn resolve_default_config(resource_dir: Option<PathBuf>) -> AppConfig {
    let root_dir = if let Some(rd) = resource_dir {
        if rd.join("public").is_dir() {
            rd
        } else {
            detect_dev_root()
        }
    } else {
        detect_dev_root()
    };

    let tools_dir = root_dir.join("tools");
    let ytdlp = std::env::var("YTDLP_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| tools_dir.join("yt-dlp.exe"));
    let ffmpeg = std::env::var("FFMPEG_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let bundled = tools_dir.join("ffmpeg.exe");
            if bundled.is_file() {
                bundled
            } else {
                PathBuf::from("ffmpeg")
            }
        });
    let search_plugins_dir = std::env::var("YOUMP3_SEARCH_PLUGINS")
        .map(PathBuf::from)
        .ok()
        .or_else(|| {
            let d = root_dir.join("search-plugins");
            if d.is_dir() { Some(d) } else { None }
        });

    let downloads_dir = std::env::var("YOUMP3_DOWNLOADS")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            // Preserve exact Electron userData path compatibility: %APPDATA%\yoump3-local\audio
            if let Some(cfg_dir) = dirs::config_dir() {
                cfg_dir.join("yoump3-local").join("audio")
            } else {
                root_dir.join("downloads")
            }
        });

    let exports_dir = std::env::var("YOUMP3_EXPORTS").unwrap_or_else(|_| {
        dirs::download_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
    });

    AppConfig {
        root_dir,
        downloads_dir,
        exports_dir,
        ytdlp,
        ffmpeg,
        search_plugins_dir,
    }
}

fn detect_dev_root() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("public").is_dir() {
            return cwd;
        }
        if let Some(parent) = cwd.parent() {
            if parent.join("public").is_dir() {
                return parent.to_path_buf();
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1) {
            if ancestor.join("public").is_dir() {
                return ancestor.to_path_buf();
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}
