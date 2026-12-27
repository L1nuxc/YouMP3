use crate::utils::options::validate;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchOptions {
    pub service: String,
    pub query: String,
    pub page: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResultItem {
    pub id: String,
    pub service: String,
    pub url: String,
    pub title: String,
    pub artist: String,
    pub duration: Option<f64>,
    pub views: Option<i64>,
    pub thumbnail: Option<String>,
    pub description: String,
}

pub fn search_options(body: &Value) -> Result<SearchOptions> {
    let service = body
        .get("service")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !matches!(service, "youtube" | "soundcloud") {
        return Err(anyhow!("Выберите YouTube или SoundCloud."));
    }
    let query = body
        .get("query")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let qlen = query.chars().count();
    if !(2..=200).contains(&qlen) || query.chars().any(|c| (c as u32) < 0x20) {
        return Err(anyhow!("Введите запрос от 2 до 200 символов."));
    }
    let page_raw = body.get("page").and_then(|v| v.as_i64()).unwrap_or(1);
    if !(1..=3).contains(&page_raw) {
        return Err(anyhow!("Доступны первые 30 результатов."));
    }
    Ok(SearchOptions {
        service: service.to_string(),
        query,
        page: page_raw as u32,
    })
}

pub fn search_args(opts: &SearchOptions, plugins_dir: Option<&Path>) -> Vec<String> {
    let size = if opts.service == "soundcloud" { 6 } else { 10 };
    let mut args = Vec::new();
    if let Some(p) = plugins_dir {
        if p.exists() {
            args.push("--plugin-dirs".to_string());
            args.push(p.to_string_lossy().to_string());
        }
    }
    args.extend([
        "--ignore-config".to_string(),
        "--flat-playlist".to_string(),
        "--dump-single-json".to_string(),
        "--no-warnings".to_string(),
        "--socket-timeout".to_string(),
        if opts.service == "soundcloud" { "3" } else { "12" }.to_string(),
        "--retries".to_string(),
        "0".to_string(),
        "--extractor-retries".to_string(),
        "1".to_string(),
        "--playlist-start".to_string(),
        ((opts.page - 1) * size + 1).to_string(),
        "--playlist-end".to_string(),
        (opts.page * size).to_string(),
        "--".to_string(),
        format!(
            "{}{}:{}",
            if opts.service == "youtube" {
                "ytsearch"
            } else {
                "scsearch"
            },
            opts.page * size,
            opts.query
        ),
    ]);
    args
}

pub fn details_args(video_id: &str) -> Vec<String> {
    let mut args = vec![
        "--ignore-config".to_string(),
        "--skip-download".to_string(),
        "--dump-single-json".to_string(),
        "--no-playlist".to_string(),
        "--socket-timeout".to_string(),
        "12".to_string(),
    ];
    if let Ok(node_bin) = std::env::var("YOUMP3_NODE") {
        if !node_bin.is_empty() && Path::new(&node_bin).is_file() {
            args.push("--js-runtimes".to_string());
            args.push(format!("node:{node_bin}"));
        }
    }
    args.push("--".to_string());
    args.push(format!("https://www.youtube.com/watch?v={video_id}"));
    args
}

fn is_allowed_thumb(s: &str) -> bool {
    let Ok(u) = Url::parse(s) else {
        return false;
    };
    let host = u.host_str().unwrap_or("");
    u.scheme() == "https"
        && (host == "ytimg.com"
            || host.ends_with(".ytimg.com")
            || host == "sndcdn.com"
            || host.ends_with(".sndcdn.com"))
}

pub fn normalize_results(data: &Value, service: &str) -> Vec<SearchResultItem> {
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    let Some(entries) = data.get("entries").and_then(|v| v.as_array()) else {
        return items;
    };
    for e in entries {
        let id = e
            .get("id")
            .and_then(|v| v.as_str().map(|s| s.to_string()).or_else(|| v.as_i64().map(|n| n.to_string())))
            .unwrap_or_default();
        let candidate = if service == "youtube" {
            format!("https://www.youtube.com/watch?v={id}")
        } else {
            e.get("webpage_url")
                .or_else(|| e.get("url"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        let Ok(validated) = validate(&candidate, Some(service), "mp3", "192") else {
            continue;
        };
        if !seen.insert(validated.url.clone()) {
            continue;
        }
        let mut images = Vec::new();
        if let Some(t) = e.get("thumbnail").and_then(|v| v.as_str()) {
            images.push(t.to_string());
        }
        if let Some(arr) = e.get("thumbnails").and_then(|v| v.as_array()) {
            for item in arr.iter().rev() {
                if let Some(u) = item.get("url").and_then(|v| v.as_str()) {
                    images.push(u.to_string());
                }
            }
        }
        let thumbnail = images.into_iter().find(|s| is_allowed_thumb(s));
        let title: String = e
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Без названия")
            .chars()
            .take(300)
            .collect();
        let artist: String = e
            .get("artist")
            .or_else(|| e.get("uploader"))
            .or_else(|| e.get("channel"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .chars()
            .take(160)
            .collect();
        let description: String = e
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .chars()
            .take(60000)
            .collect();
        items.push(SearchResultItem {
            id,
            service: service.to_string(),
            url: validated.url,
            title,
            artist,
            duration: e.get("duration").and_then(|v| v.as_f64()).filter(|d| d.is_finite()),
            views: e.get("view_count").and_then(|v| v.as_i64()),
            thumbnail,
            description,
        });
        if items.len() >= 10 {
            break;
        }
    }
    items
}

pub async fn run_ytdlp_search(
    ytdlp: &Path,
    opts: &SearchOptions,
    plugins_dir: Option<&PathBuf>,
) -> Result<Vec<SearchResultItem>> {
    let args = search_args(opts, plugins_dir.map(|p| p.as_path()));
    let mut cmd = Command::new(ytdlp);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000);
    }
    cmd.args(&args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .map_err(|_| anyhow!("Поиск занял слишком много времени. Попробуйте ещё раз."))??;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let msg = if err.trim().is_empty() {
            "Поиск недоступен. Попробуйте позже.".to_string()
        } else {
            err.chars().rev().take(1500).collect::<String>().chars().rev().collect()
        };
        return Err(anyhow!(msg));
    }
    let data: Value =
        serde_json::from_slice(&output.stdout).map_err(|_| anyhow!("Не удалось прочитать результаты."))?;
    Ok(normalize_results(&data, &opts.service))
}

pub async fn run_ytdlp_description(ytdlp: &Path, video_id: &str) -> Result<String> {
    let args = details_args(video_id);
    let mut cmd = Command::new(ytdlp);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000);
    }
    cmd.args(&args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
        .await
        .map_err(|_| anyhow!("Поиск занял слишком много времени. Попробуйте ещё раз."))??;
    if !output.status.success() {
        return Err(anyhow!("Поиск недоступен. Попробуйте позже."));
    }
    let data: Value =
        serde_json::from_slice(&output.stdout).map_err(|_| anyhow!("Не удалось прочитать результаты."))?;
    let desc: String = data
        .get("description")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Описание отсутствует.")
        .chars()
        .take(60000)
        .collect();
    Ok(desc)
}
