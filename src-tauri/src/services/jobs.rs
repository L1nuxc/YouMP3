use crate::models::Job;
use crate::services::analyzer::{analyze_audio_file, compute_waveform_native};
use crate::utils::description_music::description_music;
use crate::utils::media::safe_name;
use crate::utils::options::{conversion_args, encode_args};
use crate::AppState;
use anyhow::{anyhow, Result};
use futures_util::StreamExt;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::fs;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use url::Url;

static PROGRESS_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"download:\s*([\d.]+)%").unwrap());
static SOURCE_FILE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^source\.(m4a|webm|ogg|mp4|mp3|wav|flac|opus|aac|mka)$").unwrap()
});
static DURATION_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"Duration:\s*(\d+):(\d+):([\d.]+)").unwrap());

pub fn terminate_pid(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("taskkill.exe");
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
        let _ = cmd
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .spawn();
    }
}

pub async fn run_command_capture(
    bin: &Path,
    args: &[String],
    timeout_secs: u64,
    owner_job_id: Option<&str>,
    state: Option<&Arc<AppState>>,
    mut on_line: impl FnMut(&str),
) -> Result<String> {
    if let (Some(jid), Some(st)) = (owner_job_id, state) {
        if st.jobs.read().get(jid).map(|j| j.status == "canceled").unwrap_or(false) {
            return Err(anyhow!("Отменено"));
        }
    }

    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000);
    }
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    let pid = child.id();
    if let (Some(p), Some(st)) = (pid, state) {
        st.active_pids.insert(p);
        if let Some(jid) = owner_job_id {
            st.job_pids.insert(jid.to_string(), p);
        }
    }

    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();

    let err_handle = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr);
        let mut buf = String::new();
        let mut line = String::new();
        while let Ok(n) = reader.read_line(&mut line).await {
            if n == 0 {
                break;
            }
            buf.push_str(&line);
            if buf.len() > 12000 {
                let start = buf.len() - 8000;
                buf = buf[start..].to_string();
            }
            line.clear();
        }
        buf
    });

    let mut out = String::new();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let run_res = tokio::time::timeout(Duration::from_secs(timeout_secs), async {
        while let Ok(n) = reader.read_line(&mut line).await {
            if n == 0 {
                break;
            }
            out.push_str(&line);
            if out.len() > 8 * 1024 * 1024 {
                return Err(anyhow!("Слишком большой ответ инструмента."));
            }
            for part in line.split(['\r', '\n']) {
                if !part.is_empty() {
                    on_line(part);
                }
            }
            line.clear();
        }
        let status = child.wait().await?;
        Ok(status)
    })
    .await;

    if let (Some(p), Some(st)) = (pid, state) {
        st.active_pids.remove(&p);
        if let Some(jid) = owner_job_id {
            st.job_pids.remove(jid);
        }
    }

    let err_text = err_handle.await.unwrap_or_default();

    let status = match run_res {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            if let Some(p) = pid {
                terminate_pid(p);
            }
            return Err(e);
        }
        Err(_) => {
            if let Some(p) = pid {
                terminate_pid(p);
            }
            return Err(anyhow!("Превышено время ожидания. Повторите задачу."));
        }
    };

    if let (Some(jid), Some(st)) = (owner_job_id, state) {
        if st.jobs.read().get(jid).map(|j| j.status == "canceled").unwrap_or(false) {
            return Err(anyhow!("Отменено"));
        }
    }

    if status.success() {
        Ok(out)
    } else {
        let msg = if err_text.trim().is_empty() {
            format!("Процесс завершился с кодом {}", status.code().unwrap_or(-1))
        } else {
            err_text
        };
        Err(anyhow!(msg))
    }
}

pub async fn probe_audio_ffmpeg(ffmpeg: &Path, file: &Path) -> String {
    let args = vec![
        "-nostdin".to_string(),
        "-hide_banner".to_string(),
        "-protocol_whitelist".to_string(),
        "file,pipe".to_string(),
        "-i".to_string(),
        file.to_string_lossy().to_string(),
    ];
    match run_command_capture(ffmpeg, &args, 30, None, None, |_| {}).await {
        Ok(s) => s,
        Err(e) => e.to_string(),
    }
}

pub fn parse_duration_from_probe(probe: &str) -> Option<f64> {
    let caps = DURATION_RE.captures(probe)?;
    let h: f64 = caps[1].parse().ok()?;
    let m: f64 = caps[2].parse().ok()?;
    let s: f64 = caps[3].parse().ok()?;
    let total = h * 3600.0 + m * 60.0 + s;
    if total.is_finite() && total > 0.0 {
        Some(total)
    } else {
        None
    }
}

pub async fn compute_waveform(ffmpeg: &Path, file: &Path, duration: f64) -> Result<Value> {
    // Primary path: 100% pure-Rust Symphonia decoding on a BELOW_NORMAL priority thread (no ffmpeg.exe!)
    if let Ok(val) = compute_waveform_native(file, duration).await {
        return Ok(val);
    }

    // Fallback for exotic codecs unsupported by Symphonia
    if !duration.is_finite() || duration <= 0.0 {
        return Err(anyhow!("Некорректная длительность аудио."));
    }
    let mut cmd = Command::new(ffmpeg);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000);
    }
    cmd.args([
        "-nostdin",
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-i",
    ])
    .arg(file)
    .args(["-vn", "-ac", "1", "-ar", "4000", "-f", "f32le", "pipe:1"])
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .map_err(|_| anyhow!("Не удалось построить волну за 60 секунд."))??;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!(if err.trim().is_empty() {
            "Не удалось прочитать аудио.".to_string()
        } else {
            err.to_string()
        }));
    }

    let mut peaks = vec![0.0f64; 900];
    let total_samples = duration * 4000.0;
    for (idx, chunk) in out.stdout.chunks_exact(4).enumerate() {
        let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]).abs() as f64;
        if v.is_finite() {
            let bin = (((idx as f64) / total_samples) * 900.0).floor() as usize;
            let clamped = bin.min(899);
            if v > peaks[clamped] {
                peaks[clamped] = v;
            }
        }
    }
    let max_val = peaks
        .iter()
        .copied()
        .fold(0.0f64, f64::max)
        .max(1e-12);
    let normalized: Vec<f64> = peaks
        .into_iter()
        .map(|v| (((v / max_val).sqrt()) * 1000.0).round() / 1000.0)
        .collect();
    Ok(json!({ "duration": duration, "peaks": normalized }))
}

async fn clean_job_temp_files(dir: &Path) {
    if let Ok(mut rd) = fs::read_dir(dir).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_lowercase();
            if lower.starts_with("source.") || lower.ends_with(".part") || name == "thumbnail-image"
            {
                let _ = fs::remove_file(dir.join(name)).await;
            }
        }
    }
}

async fn fetch_cover(client: &reqwest::Client, url_str: &str, dir: &Path) -> Result<PathBuf> {
    let u = Url::parse(url_str)?;
    let host = u.host_str().unwrap_or("");
    let ok_host = host == "ytimg.com"
        || host.ends_with(".ytimg.com")
        || host == "sndcdn.com"
        || host.ends_with(".sndcdn.com")
        || host == "dzcdn.net"
        || host.ends_with(".dzcdn.net");
    if u.scheme() != "https" || !ok_host {
        return Err(anyhow!("Обложка недоступна."));
    }
    let res = client
        .get(url_str)
        .timeout(Duration::from_secs(8))
        .send()
        .await?;
    if !res.status().is_success() {
        return Err(anyhow!("Обложка недоступна."));
    }
    let mut bytes = Vec::new();
    let mut stream = res.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
            return Err(anyhow!("Обложка слишком большая."));
        }
        bytes.extend_from_slice(&chunk);
    }
    let file = dir.join("thumbnail-image");
    fs::write(&file, bytes).await?;
    Ok(file)
}

pub async fn export_job_file(state: &Arc<AppState>, job: &mut Job) {
    let folder = match job.settings.as_ref().map(|s| s.folder.as_str()) {
        Some(f) if !f.is_empty() => f.to_string(),
        _ => return,
    };
    let Some(file) = job.file.as_deref() else {
        return;
    };
    let display = match job.artist.as_deref().filter(|s| !s.is_empty()) {
        Some(art) => format!("{art} — {}", job.track.as_deref().unwrap_or(&job.title)),
        None => job.title.clone(),
    };
    let name = safe_name(&display, &job.format);
    let src = state.downloads_dir.join(&job.id).join(file);
    let short_id = &job.id[..8.min(job.id.len())];
    for n in 0..1000u32 {
        let candidate_name = match n {
            0 => name.clone(),
            1 => format!("{short_id} — {name}"),
            _ => format!("{short_id}-{n} — {name}"),
        };
        let candidate = Path::new(&folder).join(&candidate_name);
        if candidate.exists() {
            continue;
        }
        match fs::copy(&src, &candidate).await {
            Ok(_) => {
                job.exported = Some(candidate.to_string_lossy().to_string());
                job.export_error = None;
                return;
            }
            Err(e) => {
                job.export_error = Some(format!("Не удалось сохранить в папку: {e}"));
                return;
            }
        }
    }
    job.export_error = Some("Не удалось подобрать свободное имя файла.".to_string());
}

pub fn pump_jobs(state: Arc<AppState>) {
    if state.working.swap(true, Ordering::SeqCst) {
        return;
    }
    tokio::spawn(async move {
        loop {
            let next_id = {
                let map = state.jobs.read();
                map.values()
                    .find(|j| j.status == "queued")
                    .map(|j| j.id.clone())
            };
            let Some(jid) = next_id else {
                break;
            };
            process_single_job(&state, &jid).await;
        }
        state.working.store(false, Ordering::SeqCst);
    });
}

async fn process_single_job(state: &Arc<AppState>, job_id: &str) {
    let dir = state.downloads_dir.join(job_id);
    let res: Result<()> = async {
        fs::create_dir_all(&dir).await?;
        let job_snapshot = {
            let map = state.jobs.read();
            map.get(job_id).cloned()
        };
        let Some(mut job) = job_snapshot else {
            return Ok(());
        };
        if job.status == "canceled" {
            return Ok(());
        }

        if job.kind.as_deref() == Some("trim") {
            let parent_id = job.parent_id.clone().unwrap_or_default();
            let parent = state.jobs.read().get(&parent_id).cloned();
            let Some(parent) = parent else {
                return Err(anyhow!("Исходник недоступен."));
            };
            if parent.status != "done"
                || parent.deleted_at.is_some()
                || parent.editing.unwrap_or(false)
            {
                return Err(anyhow!("Исходник недоступен."));
            }
            let out_file = format!("audio.{}", job.format);
            job.status = "converting".into();
            job.file = Some(out_file.clone());
            if parent.cover.unwrap_or(false)
                && job.settings.as_ref().map(|s| s.cover).unwrap_or(true)
            {
                let _ = fs::copy(
                    state.downloads_dir.join(&parent.id).join("cover.jpg"),
                    dir.join("cover.jpg"),
                )
                .await;
                job.cover = Some(true);
            }
            {
                let mut map = state.jobs.write();
                map.insert(job.id.clone(), job.clone());
            }
            state.invalidate_jobs_cache();
            let cover_path = if job.cover.unwrap_or(false) {
                Some(dir.join("cover.jpg"))
            } else {
                None
            };
            let args = encode_args(
                &job,
                cover_path.as_deref(),
                &state
                    .downloads_dir
                    .join(&parent.id)
                    .join(parent.file.as_deref().unwrap_or("")),
                &dir.join(&out_file),
            );
            run_command_capture(&state.ffmpeg, &args, 1800, Some(&job.id), Some(state), |_| {})
                .await?;
            let meta = fs::metadata(dir.join(&out_file)).await?;
            job.size = Some(meta.len());
            job.progress = 100.0;
            if state
                .jobs
                .read()
                .get(&job.id)
                .map(|j| j.status == "canceled")
                .unwrap_or(false)
            {
                return Ok(());
            }
            export_job_file(state, &mut job).await;
            job.status = "done".into();
            state.jobs.write().insert(job.id.clone(), job);
            return Ok(());
        }

        clean_job_temp_files(&dir).await;
        {
            if let Some(j) = state.jobs.write().get_mut(job_id) {
                j.status = "info".into();
            }
            state.invalidate_jobs_cache();
        }

        let mut info_args = vec![
            "--ignore-config".to_string(),
            "--no-playlist".to_string(),
            "--socket-timeout".to_string(),
            "30".to_string(),
            "--skip-download".to_string(),
            "--dump-single-json".to_string(),
            "--".to_string(),
            job.url.clone().unwrap_or_default(),
        ];
        if let Ok(node_bin) = std::env::var("YOUMP3_NODE") {
            if !node_bin.is_empty() && Path::new(&node_bin).is_file() {
                info_args.insert(1, format!("node:{node_bin}"));
                info_args.insert(1, "--js-runtimes".to_string());
            }
        }
        let info_text = run_command_capture(
            &state.ytdlp,
            &info_args,
            1800,
            Some(&job.id),
            Some(state),
            |_| {},
        )
        .await?;
        let info: Value = serde_json::from_str(&info_text)?;
        if info.get("entries").is_some()
            || info.get("_type").and_then(|v| v.as_str()) == Some("playlist")
        {
            return Err(anyhow!("Вставьте ссылку на отдельный трек, а не плейлист."));
        }
        if let Some(ext_key) = info.get("extractor_key").and_then(|v| v.as_str()) {
            if !ext_key.eq_ignore_ascii_case("youtube")
                && !ext_key.eq_ignore_ascii_case("soundcloud")
            {
                return Err(anyhow!(
                    "Ссылка должна вести на видео YouTube или трек SoundCloud."
                ));
            }
        }
        if info.get("is_live").and_then(|v| v.as_bool()).unwrap_or(false) {
            return Err(anyhow!("Дождитесь окончания прямой трансляции."));
        }

        let source_id = info
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if !job.force.unwrap_or(false) {
            if let Some(ref sid) = source_id {
                let mode = state.job_mode(&job);
                let dup = state.jobs.read().values().any(|j| {
                    j.id != job.id
                        && state.job_mode(j) == mode
                        && j.deleted_at.is_none()
                        && j.status == "done"
                        && j.source_id.as_deref() == Some(sid.as_str())
                        && j.service == job.service
                });
                if dup {
                    return Err(anyhow!(
                        "Этот трек уже есть в библиотеке (распознана короткая ссылка)."
                    ));
                }
            }
        }

        let desc: String = info
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .chars()
            .take(60000)
            .collect();
        let desc_analysis = serde_json::to_value(description_music(&desc)).ok();
        let meta = job.catalog_meta.clone();
        let title: String = meta
            .as_ref()
            .map(|m| m.title.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| info.get("track").and_then(|v| v.as_str()))
            .or_else(|| info.get("title").and_then(|v| v.as_str()))
            .unwrap_or("Без названия")
            .chars()
            .take(500)
            .collect();
        let artist: String = meta
            .as_ref()
            .map(|m| m.artist.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| info.get("artist").and_then(|v| v.as_str()))
            .or_else(|| info.get("creator").and_then(|v| v.as_str()))
            .or_else(|| info.get("uploader").and_then(|v| v.as_str()))
            .unwrap_or("")
            .chars()
            .take(200)
            .collect();
        let album: String = meta
            .as_ref()
            .map(|m| m.album.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| info.get("album").and_then(|v| v.as_str()))
            .unwrap_or("")
            .chars()
            .take(200)
            .collect();

        job.description = Some(desc);
        job.description_analysis = desc_analysis;
        job.title = title.clone();
        job.track = Some(title);
        job.artist = Some(artist);
        job.album = Some(album);
        job.source_id = source_id;
        job.duration = info.get("duration").and_then(|v| v.as_f64());
        job.status = "downloading".into();
        state.jobs.write().insert(job.id.clone(), job.clone());
        let _ = state.persist_jobs().await;

        let dl_args = conversion_args(&job, &dir, Some(&state.ffmpeg));
        let st_prog = Arc::clone(state);
        let jid_prog = job.id.clone();
        run_command_capture(&state.ytdlp, &dl_args, 1800, Some(&job.id), Some(state), |line| {
            if let Some(caps) = PROGRESS_RE.captures(line) {
                if let Ok(pct) = caps[1].parse::<f64>() {
                    let next = pct.min(99.0);
                    let mut map = st_prog.jobs.write();
                    if let Some(j) = map.get_mut(&jid_prog) {
                        if (j.progress - next).abs() > 0.01 {
                            j.progress = next;
                            st_prog.invalidate_jobs_cache();
                        }
                    }
                }
            }
            if line.contains("[ExtractAudio]") {
                let mut map = st_prog.jobs.write();
                if let Some(j) = map.get_mut(&jid_prog) {
                    j.status = "converting".into();
                    j.progress = 99.0;
                    st_prog.invalidate_jobs_cache();
                }
            }
        })
        .await?;

        let mut source_name = None;
        let mut rd = fs::read_dir(&dir).await?;
        while let Ok(Some(entry)) = rd.next_entry().await {
            let name = entry.file_name().to_string_lossy().to_string();
            if SOURCE_FILE_RE.is_match(&name) {
                source_name = Some(name);
                break;
            }
        }
        let source = source_name.ok_or_else(|| anyhow!("Исходная аудиодорожка не найдена."))?;

        let out_file = format!("audio.{}", job.format);
        job.status = "converting".into();
        job.progress = 99.0;
        job.file = Some(out_file.clone());
        state.jobs.write().insert(job.id.clone(), job.clone());
        state.invalidate_jobs_cache();

        let preferred_cover = meta
            .as_ref()
            .map(|m| m.cover_url.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| info.get("thumbnail").and_then(|v| v.as_str()));
        if let Some(cov_url) = preferred_cover {
            if job.settings.as_ref().map(|s| s.cover).unwrap_or(true) {
                let thumb = match fetch_cover(&state.no_redirect_client, cov_url, &dir).await {
                    Ok(p) => Some(p),
                    Err(_) => {
                        if let Some(alt) = info.get("thumbnail").and_then(|v| v.as_str()) {
                            if alt != cov_url {
                                fetch_cover(&state.no_redirect_client, alt, &dir).await.ok()
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                };
                if let Some(thumb_path) = thumb {
                    let cov_args = vec![
                        "-nostdin".into(),
                        "-v".into(),
                        "error".into(),
                        "-y".into(),
                        "-protocol_whitelist".into(),
                        "file,pipe".into(),
                        "-i".into(),
                        thumb_path.to_string_lossy().to_string(),
                        "-frames:v".into(),
                        "1".into(),
                        "-vf".into(),
                        "scale=600:600:force_original_aspect_ratio=decrease".into(),
                        dir.join("cover.jpg").to_string_lossy().to_string(),
                    ];
                    if run_command_capture(
                        &state.ffmpeg,
                        &cov_args,
                        60,
                        Some(&job.id),
                        Some(state),
                        |_| {},
                    )
                    .await
                    .is_ok()
                    {
                        job.cover = Some(true);
                    } else {
                        job.cover_warning =
                            Some("Обложка недоступна; аудио сохранено без неё.".into());
                    }
                    let _ = fs::remove_file(&thumb_path).await;
                } else {
                    job.cover_warning = Some("Обложка недоступна; аудио сохранено без неё.".into());
                }
            }
        }

        let cover_path = if job.cover.unwrap_or(false) {
            Some(dir.join("cover.jpg"))
        } else {
            None
        };
        let enc_args = encode_args(&job, cover_path.as_deref(), &dir.join(&source), &dir.join(&out_file));
        run_command_capture(&state.ffmpeg, &enc_args, 1800, Some(&job.id), Some(state), |_| {})
            .await?;
        let _ = fs::remove_file(dir.join(&source)).await;

        let meta_out = fs::metadata(dir.join(&out_file)).await?;
        job.size = Some(meta_out.len());
        job.progress = 100.0;
        if state
            .jobs
            .read()
            .get(&job.id)
            .map(|j| j.status == "canceled")
            .unwrap_or(false)
        {
            return Ok(());
        }
        export_job_file(state, &mut job).await;
        job.status = "done".into();
        state.jobs.write().insert(job.id.clone(), job);
        Ok(())
    }
    .await;

    if let Err(e) = res {
        let mut map = state.jobs.write();
        if let Some(j) = map.get_mut(job_id) {
            if j.status != "canceled" {
                j.status = "error".into();
                let root_str = state.root_dir.to_string_lossy();
                let clean = e.to_string().replace(root_str.as_ref(), "[локальная папка]");
                let clipped: String = clean
                    .chars()
                    .rev()
                    .take(2000)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
                j.error = Some(clipped);
            }
        }
    }
    clean_job_temp_files(&dir).await;
    let _ = state.persist_jobs().await;
}

pub fn start_analysis(state: Arc<AppState>, job_id: String) {
    state.analyzing.store(true, Ordering::SeqCst);
    tokio::spawn(async move {
        let res: Result<()> = async {
            let job_opt = {
                let mut map = state.jobs.write();
                if let Some(j) = map.get_mut(&job_id) {
                    j.analysis_status = Some("running".into());
                    j.analysis_error = None;
                    Some(j.clone())
                } else {
                    None
                }
            };
            let _ = state.persist_jobs().await;
            let Some(mut job) = job_opt else {
                return Ok(());
            };

            if job.url.is_some() && job.description.is_none() {
                let args = vec![
                    "--ignore-config".into(),
                    "--skip-download".into(),
                    "--dump-single-json".into(),
                    "--no-playlist".into(),
                    "--socket-timeout".into(),
                    "12".into(),
                    "--".into(),
                    job.url.clone().unwrap(),
                ];
                match run_command_capture(&state.ytdlp, &args, 30, None, Some(&state), |_| {}).await
                {
                    Ok(txt) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                            let d: String = v
                                .get("description")
                                .and_then(|s| s.as_str())
                                .unwrap_or("")
                                .chars()
                                .take(60000)
                                .collect();
                            job.description = Some(d);
                        }
                    }
                    Err(_) => {
                        job.description_warning =
                            Some("Описание недоступно; используется локальный анализ.".into());
                    }
                }
            }

            let declared = description_music(job.description.as_deref().unwrap_or(""));
            let need_bpm = declared.bpm.is_none();
            let need_key = declared.key.is_none();
            job.description_analysis = serde_json::to_value(&declared).ok();

            if !need_bpm && !need_key {
                job.analysis_status = Some("done".into());
                state.jobs.write().insert(job.id.clone(), job);
                let _ = state.persist_jobs().await;
                return Ok(());
            }

            let file_path = state
                .downloads_dir
                .join(&job.id)
                .join(job.file.as_deref().unwrap_or(""));
            match analyze_audio_file(&state.ffmpeg, &file_path, need_bpm, need_key).await {
                Ok(val) => {
                    job.analysis = Some(val);
                    job.analysis_status = Some("done".into());
                }
                Err(e) => {
                    job.analysis_status = Some("error".into());
                    job.analysis_error = Some(e.to_string());
                }
            }
            state.jobs.write().insert(job.id.clone(), job);
            let _ = state.persist_jobs().await;
            Ok(())
        }
        .await;

        if let Err(e) = res {
            if let Some(j) = state.jobs.write().get_mut(&job_id) {
                j.analysis_status = Some("error".into());
                j.analysis_error = Some(e.to_string());
            }
            let _ = state.persist_jobs().await;
        }
        state.analyzing.store(false, Ordering::SeqCst);
    });
}
