use crate::db::backup::{validate_collections, CollectionsSnapshot};
use crate::models::{Job, Preferences};
use crate::utils::now_ms;
use anyhow::{anyhow, Result};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use regex::Regex;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use tokio::fs;
use uuid::Uuid;

static UUID_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$").unwrap());
static JOB_FILE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,160}\.(mp3|wav|flac|m4a|opus|ogg)$").unwrap()
});
static DISPOSABLE_AUDIO_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(audio|edited-[a-f0-9-]+)\.(mp3|wav|flac|m4a|opus|ogg)$").unwrap()
});
static DISPOSABLE_SOURCE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^source\.(m4a|webm|ogg|mp4|mp3|wav|flac|opus|aac|mka)(\.part)?$").unwrap()
});

static FILE_LOCKS: Lazy<Mutex<HashMap<PathBuf, std::sync::Arc<tokio::sync::Mutex<()>>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

pub fn valid_job(j: &Job) -> bool {
    UUID_RE.is_match(&j.id)
        && matches!(
            j.format.as_str(),
            "mp3" | "wav" | "flac" | "m4a" | "opus" | "ogg"
        )
        && matches!(
            j.status.as_str(),
            "queued" | "info" | "downloading" | "converting" | "done" | "error" | "canceled"
        )
        && (j.status != "done" || j.file.is_some())
        && j.file
            .as_deref()
            .map(|f| JOB_FILE_RE.is_match(f))
            .unwrap_or(true)
}

pub fn job_directory(root: &Path, id: &str) -> Result<PathBuf> {
    if !UUID_RE.is_match(id) {
        return Err(anyhow!("Некорректный идентификатор"));
    }
    let root_abs = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let dest = root_abs.join(id);
    if dest.parent() != Some(root_abs.as_path()) {
        return Err(anyhow!("Недопустимый путь"));
    }
    Ok(dest)
}

pub fn valid_preferences(p: &Preferences) -> bool {
    static KEY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[a-z-]{1,40}$").unwrap());
    p.iter()
        .all(|(k, v)| KEY_RE.is_match(k) && v.len() <= 1024 * 1024)
}

pub async fn read_json<T, F>(
    file: &Path,
    fallback: T,
    valid: F,
    warnings: &Mutex<Vec<String>>,
) -> T
where
    T: DeserializeOwned + Serialize,
    F: Fn(&T) -> bool,
{
    let bak = PathBuf::from(format!("{}.bak", file.display()));
    for (idx, candidate) in [file.to_path_buf(), bak].into_iter().enumerate() {
        match fs::read_to_string(&candidate).await {
            Ok(text) => match serde_json::from_str::<T>(&text) {
                Ok(val) if valid(&val) => {
                    if idx == 1 {
                        if let Some(name) = file.file_name().and_then(|s| s.to_str()) {
                            warnings
                                .lock()
                                .push(format!("Восстановлена копия {name}"));
                        }
                        let rec = PathBuf::from(format!("{}.recover", file.display()));
                        if let Ok(serialized) = serde_json::to_string(&val) {
                            let _ = fs::write(&rec, serialized).await;
                            let _ = fs::rename(&rec, file).await;
                        }
                    }
                    return val;
                }
                _ => {
                    if let Some(name) = candidate.file_name().and_then(|s| s.to_str()) {
                        warnings.lock().push(format!("Ошибка чтения {name}"));
                    }
                    if idx == 0 {
                        let damaged =
                            PathBuf::from(format!("{}.damaged-{}", file.display(), now_ms()));
                        let _ = fs::copy(file, damaged).await;
                    }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                if let Some(name) = candidate.file_name().and_then(|s| s.to_str()) {
                    warnings.lock().push(format!("Ошибка чтения {name}"));
                }
            }
        }
    }
    fallback
}

pub async fn atomic_json<T: Serialize>(file: &Path, value: &T) -> Result<()> {
    let text = serde_json::to_string(value)?;
    let lock = {
        let mut map = FILE_LOCKS.lock();
        map.entry(file.to_path_buf())
            .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let _guard = lock.lock().await;
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).await?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", file.display()));
    let bak = PathBuf::from(format!("{}.bak", file.display()));
    fs::write(&tmp, text).await?;
    if let Err(e) = fs::copy(file, &bak).await {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(e.into());
        }
    }
    fs::rename(&tmp, file).await?;
    Ok(())
}

async fn ensure_regular(file: &Path) -> Result<std::fs::Metadata> {
    let meta = fs::symlink_metadata(file).await?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(anyhow!("Ожидался обычный файл"));
    }
    Ok(meta)
}

async fn ensure_directory(dir: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(dir).await?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(anyhow!(
            "Ссылки вместо папок библиотеки не поддерживаются."
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub schema: u32,
    pub created: i64,
    pub jobs: Vec<Job>,
    #[serde(default)]
    pub games: serde_json::Value,
    #[serde(default)]
    pub preferences: Preferences,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub music: Option<CollectionsSnapshot>,
}

pub async fn backup_library(
    root: &Path,
    destination: &Path,
    jobs: &[Job],
    preferences: &Preferences,
    music: Option<CollectionsSnapshot>,
) -> Result<PathBuf> {
    validate_collections(music.as_ref())?;
    let base = std::fs::canonicalize(destination).unwrap_or_else(|_| destination.to_path_buf());
    let source = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let norm = |p: &Path| {
        let s = p.to_string_lossy().to_string();
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    let bn = norm(&base);
    let sn = norm(&source);
    let sep = std::path::MAIN_SEPARATOR;
    if bn == sn || bn.starts_with(&format!("{sn}{sep}")) {
        return Err(anyhow!("Выберите папку вне библиотеки."));
    }

    let iso = chrono::Utc::now()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        .replace([':', '.'], "-");
    let short_id = &Uuid::new_v4().to_string()[..8];
    let folder = base.join(format!("YouMP3-backup-{iso}-{short_id}"));

    let entries: Vec<Job> = jobs
        .iter()
        .filter(|j| j.status == "done" && j.deleted_at.is_none())
        .map(|j| {
            let mut safe = j.clone();
            safe.exported = None;
            safe.settings = None;
            safe.editing = None;
            safe.pending_cover = None;
            safe
        })
        .collect();

    let manifest = BackupManifest {
        schema: 1,
        created: now_ms(),
        jobs: entries.clone(),
        games: serde_json::json!({}),
        preferences: preferences.clone(),
        music,
    };
    let manifest_bytes = serde_json::to_vec(&manifest)?;
    if entries.len() > 20_000 || manifest_bytes.len() > 32 * 1024 * 1024 {
        return Err(anyhow!("Слишком большой индекс резервной копии."));
    }

    for job in &entries {
        if !valid_job(job) {
            return Err(anyhow!("Некорректная запись в библиотеке."));
        }
        let dir = job_directory(&source, &job.id)?;
        ensure_directory(&dir).await?;
        let file = job
            .file
            .as_deref()
            .ok_or_else(|| anyhow!("Некорректная запись в библиотеке."))?;
        ensure_regular(&dir.join(file)).await?;
        if job.cover.unwrap_or(false) {
            ensure_regular(&dir.join("cover.jpg")).await?;
        }
    }

    fs::create_dir_all(&folder).await?;
    for job in &entries {
        let dir = job_directory(&source, &job.id)?;
        let file = job.file.as_deref().unwrap();
        let target = folder.join(&job.id);
        fs::create_dir_all(&target).await?;
        fs::copy(dir.join(file), target.join(file)).await?;
        if job.cover.unwrap_or(false) {
            fs::copy(dir.join("cover.jpg"), target.join("cover.jpg")).await?;
        }
    }
    atomic_json(&folder.join("backup.json"), &manifest).await?;
    Ok(folder)
}

pub struct RepairedJob {
    pub id: String,
    pub file: String,
    pub size: u64,
    pub cover: bool,
}

pub struct RestoreResult {
    pub jobs: Vec<Job>,
    pub repaired: Vec<RepairedJob>,
    pub music: Option<CollectionsSnapshot>,
    pub preferences: Preferences,
}

pub async fn restore_library(
    root: &Path,
    folder: &Path,
    existing: &HashMap<String, Job>,
) -> Result<RestoreResult> {
    let file = folder.join("backup.json");
    let meta = fs::metadata(&file).await?;
    if meta.len() > 32 * 1024 * 1024 {
        return Err(anyhow!("Слишком большой индекс резервной копии."));
    }
    let text = fs::read_to_string(&file).await?;
    let manifest: BackupManifest =
        serde_json::from_str(&text).map_err(|_| anyhow!("Некорректная резервная копия."))?;
    if manifest.schema != 1
        || manifest.jobs.len() > 20_000
        || !manifest
            .jobs
            .iter()
            .all(|j| valid_job(j) && j.file.is_some() && j.status == "done")
    {
        return Err(anyhow!("Некорректная резервная копия."));
    }
    validate_collections(manifest.music.as_ref())?;

    for j in &manifest.jobs {
        let dir = job_directory(folder, &j.id)?;
        ensure_directory(&dir).await?;
        ensure_regular(&dir.join(j.file.as_deref().unwrap())).await?;
        if j.cover.unwrap_or(false) {
            ensure_regular(&dir.join("cover.jpg")).await?;
        }
    }

    let mut restored = Vec::new();
    let mut moved = Vec::new();
    let mut repaired = Vec::new();
    let mut seen = HashSet::new();
    let stage = root.join(format!(".restore-{}", Uuid::new_v4()));
    fs::create_dir_all(&stage).await?;

    let op: Result<()> = async {
        for job in &manifest.jobs {
            if !seen.insert(job.id.clone()) {
                continue;
            }
            let dest = job_directory(root, &job.id)?;
            let job_file = job.file.as_deref().unwrap();
            if let Some(cur) = existing.get(&job.id) {
                if cur.status != "done" || cur.file.is_none() {
                    continue;
                }
                let cur_file = cur.file.as_deref().unwrap();
                if ensure_regular(&dest.join(cur_file)).await.is_ok() {
                    continue;
                }
                fs::create_dir_all(&dest).await?;
                fs::copy(folder.join(&job.id).join(job_file), dest.join(job_file)).await?;
                if job.cover.unwrap_or(false) && ensure_regular(&dest.join("cover.jpg")).await.is_err()
                {
                    fs::copy(folder.join(&job.id).join("cover.jpg"), dest.join("cover.jpg")).await?;
                }
                let s = fs::metadata(dest.join(job_file)).await?;
                repaired.push(RepairedJob {
                    id: job.id.clone(),
                    file: job_file.to_string(),
                    size: s.len(),
                    cover: cur.cover.unwrap_or(false) || job.cover.unwrap_or(false),
                });
                continue;
            }
            if fs::symlink_metadata(&dest).await.is_ok() {
                continue;
            }
            let target = stage.join(&job.id);
            fs::create_dir_all(&target).await?;
            fs::copy(folder.join(&job.id).join(job_file), target.join(job_file)).await?;
            if job.cover.unwrap_or(false) {
                fs::copy(
                    folder.join(&job.id).join("cover.jpg"),
                    target.join("cover.jpg"),
                )
                .await?;
            }
            let mut safe = job.clone();
            safe.settings = None;
            safe.exported = None;
            safe.deleted_at = None;
            safe.status = "done".to_string();
            safe.editing = Some(false);
            safe.missing = Some(false);
            restored.push(safe);
        }

        for j in &restored {
            fs::rename(stage.join(&j.id), job_directory(root, &j.id)?).await?;
            moved.push(j.id.clone());
        }
        Ok(())
    }
    .await;

    if let Err(e) = op {
        for id in moved.into_iter().rev() {
            if let Ok(src) = job_directory(root, &id) {
                let _ = fs::rename(src, stage.join(&id)).await;
            }
        }
        let _ = fs::remove_dir_all(&stage).await;
        return Err(e);
    }

    let _ = fs::remove_dir_all(&stage).await;
    Ok(RestoreResult {
        jobs: restored,
        repaired,
        music: manifest.music,
        preferences: manifest.preferences,
    })
}

fn is_disposable(name: &str, current: Option<&str>) -> bool {
    if Some(name) == current {
        return false;
    }
    DISPOSABLE_AUDIO_RE.is_match(name)
        || DISPOSABLE_SOURCE_RE.is_match(name)
        || name.to_lowercase().ends_with(".part")
        || matches!(name, "custom-image" | "pending-cover.jpg" | "thumbnail-image")
}

#[derive(Debug, Clone, Serialize)]
pub struct StorageReport {
    pub bytes: u64,
    pub unused: u64,
    pub missing: usize,
    pub deleted: usize,
}

pub async fn storage_report(root: &Path, jobs: &mut [Job]) -> StorageReport {
    let mut bytes = 0u64;
    let mut unused = 0u64;
    let mut missing = 0usize;
    let mut deleted = 0usize;

    for job in jobs.iter_mut() {
        if job.deleted_at.is_some() {
            deleted += 1;
        }
        let mut found = false;
        if let Ok(dir) = job_directory(root, &job.id) {
            if ensure_directory(&dir).await.is_ok() {
                if let Ok(mut rd) = fs::read_dir(&dir).await {
                    while let Ok(Some(entry)) = rd.next_entry().await {
                        if let Ok(ft) = entry.file_type().await {
                            if !ft.is_file() {
                                continue;
                            }
                            if let Ok(meta) = entry.metadata().await {
                                let sz = meta.len();
                                bytes += sz;
                                let name = entry.file_name().to_string_lossy().to_string();
                                if Some(name.as_str()) == job.file.as_deref() {
                                    found = true;
                                }
                                if is_disposable(&name, job.file.as_deref()) {
                                    unused += sz;
                                }
                            }
                        }
                    }
                }
            }
        }
        let is_missing = job.status == "done" && !found;
        job.missing = Some(is_missing);
        if is_missing && job.deleted_at.is_none() {
            missing += 1;
        }
    }

    StorageReport {
        bytes,
        unused,
        missing,
        deleted,
    }
}

pub async fn clean_storage(root: &Path, jobs: &mut [Job], purge: bool) -> Result<()> {
    for job in jobs.iter_mut() {
        let dir = job_directory(root, &job.id)?;
        match ensure_directory(&dir).await {
            Ok(()) => {}
            Err(e) => {
                if let Some(ioe) = e.downcast_ref::<std::io::Error>() {
                    if ioe.kind() == std::io::ErrorKind::NotFound {
                        continue;
                    }
                }
                if !dir.exists() {
                    continue;
                }
                return Err(e);
            }
        }
        if purge && job.deleted_at.is_some() {
            let _ = fs::remove_dir_all(&dir).await;
            continue;
        }
        let mut rd = fs::read_dir(&dir).await?;
        while let Ok(Some(entry)) = rd.next_entry().await {
            let name = entry.file_name().to_string_lossy().to_string();
            if is_disposable(&name, job.file.as_deref()) {
                let p = dir.join(&name);
                if ensure_regular(&p).await.is_ok() {
                    let _ = fs::remove_file(&p).await;
                    if name == "pending-cover.jpg" {
                        job.pending_cover = Some(false);
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn test_atomic_json_and_backup_restore() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("test.json");
        let warnings = Mutex::new(Vec::new());
        atomic_json(&file, &serde_json::json!({"a": 1})).await.unwrap();
        let read: serde_json::Value = read_json(&file, serde_json::json!({}), |_| true, &warnings).await;
        assert_eq!(read["a"], 1);
    }
}
