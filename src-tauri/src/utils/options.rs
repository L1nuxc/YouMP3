use crate::models::Job;
use once_cell::sync::Lazy;
use regex::Regex;
use std::path::Path;
use url::Url;

static SC_SHORT_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[a-zA-Z0-9]+$").unwrap());
static SC_PART_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[\w-]+$").unwrap());
static SC_SECRET_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^s-[\w]+$").unwrap());
static YT_SHORTS_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^/(?:shorts|live)/([^/]+)$").unwrap());
static YT_ID_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[\w-]{11}$").unwrap());

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedOptions {
    pub url: String,
    pub service: String,
    pub format: String,
    pub quality: String,
}

pub fn validate(
    raw_url: &str,
    requested_service: Option<&str>,
    format: &str,
    quality: &str,
) -> Result<ValidatedOptions, String> {
    let url = Url::parse(raw_url)
        .map_err(|_| "Вставьте корректную ссылку YouTube или SoundCloud.".to_string())?;
    let host = url.host_str().unwrap_or("");
    let soundcloud = matches!(
        host,
        "soundcloud.com" | "www.soundcloud.com" | "m.soundcloud.com" | "on.soundcloud.com"
    );
    let youtube = matches!(
        host,
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtu.be"
    );
    if url.scheme() != "https"
        || (!soundcloud && !youtube)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err("Поддерживаются только HTTPS-ссылки YouTube и SoundCloud.".to_string());
    }

    let service = if soundcloud { "soundcloud" } else { "youtube" };
    if let Some(req_srv) = requested_service {
        if !req_srv.is_empty() && req_srv != service {
            return Err(format!(
                "Ссылка относится к другой вкладке. Выберите {}.",
                if soundcloud { "SoundCloud" } else { "YouTube" }
            ));
        }
    }

    let canonical = if soundcloud {
        let parts: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
        let ok = if host == "on.soundcloud.com" {
            parts.len() == 1 && SC_SHORT_RE.is_match(parts[0])
        } else {
            let reserved = matches!(
                parts.get(1).copied(),
                Some("sets" | "likes" | "reposts" | "tracks" | "albums" | "popular-tracks")
            );
            (parts.len() == 2 || parts.len() == 3)
                && SC_PART_RE.is_match(parts[0])
                && SC_PART_RE.is_match(parts[1])
                && !reserved
                && (parts.len() == 2 || SC_SECRET_RE.is_match(parts[2]))
        };
        if !ok {
            return Err(
                "Нужна ссылка на отдельный трек SoundCloud, а не профиль или плейлист.".to_string(),
            );
        }
        format!("{}{}", url.origin().ascii_serialization(), url.path())
    } else {
        let id = if host == "youtu.be" {
            url.path().strip_prefix('/').map(|s| s.to_string())
        } else if url.path() == "/watch" {
            url.query_pairs()
                .find(|(k, _)| k == "v")
                .map(|(_, v)| v.to_string())
        } else {
            YT_SHORTS_RE
                .captures(url.path())
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().to_string())
        };
        let vid = id.unwrap_or_default();
        if !YT_ID_RE.is_match(&vid) {
            return Err(
                "Нужна ссылка на отдельное видео, Shorts или запись трансляции.".to_string(),
            );
        }
        format!("https://www.youtube.com/watch?v={vid}")
    };

    let allowed = match format {
        "mp3" => matches!(quality, "128" | "192" | "256" | "320"),
        "wav" | "flac" => matches!(quality, "16" | "24"),
        "m4a" => matches!(quality, "128" | "192" | "256"),
        "opus" => matches!(quality, "96" | "128" | "192"),
        _ => false,
    };
    if !allowed {
        return Err("Недопустимый формат или качество.".to_string());
    }

    Ok(ValidatedOptions {
        url: canonical,
        service: service.to_string(),
        format: format.to_string(),
        quality: quality.to_string(),
    })
}

pub fn conversion_args(job: &Job, dir: &Path, ffmpeg_path: Option<&Path>) -> Vec<String> {
    let mut args = vec![
        "--ignore-config".to_string(),
        "--no-playlist".to_string(),
        "--playlist-items".to_string(),
        "1".to_string(),
        "--newline".to_string(),
        "--no-colors".to_string(),
        "--socket-timeout".to_string(),
        "30".to_string(),
        "--retries".to_string(),
        "3".to_string(),
        "-f".to_string(),
        "bestaudio/best".to_string(),
        "--progress-template".to_string(),
        "download:download:%(progress._percent_str)s".to_string(),
        "-o".to_string(),
        dir.join("source.%(ext)s").to_string_lossy().to_string(),
    ];
    if let Ok(node_bin) = std::env::var("YOUMP3_NODE") {
        if !node_bin.is_empty() && Path::new(&node_bin).is_file() {
            args.push("--js-runtimes".to_string());
            args.push(format!("node:{node_bin}"));
        }
    }
    if let Some(ff) = ffmpeg_path {
        if let Some(parent) = ff.parent() {
            if !parent.as_os_str().is_empty() {
                args.push("--ffmpeg-location".to_string());
                args.push(parent.to_string_lossy().to_string());
            }
        }
    }
    args.push("--".to_string());
    args.push(job.url.clone().unwrap_or_default());
    args
}

pub fn encode_args(
    job: &Job,
    cover_path: Option<&Path>,
    source: &Path,
    output: &Path,
) -> Vec<String> {
    let quality = job.quality.as_deref().unwrap_or("192");
    let codec = match job.format.as_str() {
        "ogg" => "libvorbis",
        "mp3" => "libmp3lame",
        "m4a" => "aac",
        "opus" => "libopus",
        "flac" => "flac",
        "wav" => {
            if quality == "24" {
                "pcm_s24le"
            } else {
                "pcm_s16le"
            }
        }
        _ => "libmp3lame",
    };

    let mut args = vec![
        "-nostdin".to_string(),
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-y".to_string(),
        "-protocol_whitelist".to_string(),
        "file,pipe".to_string(),
        "-i".to_string(),
        source.to_string_lossy().to_string(),
    ];

    let include_cover = job.settings.as_ref().map(|s| s.cover).unwrap_or(true);
    if let Some(cp) = cover_path {
        if include_cover && matches!(job.format.as_str(), "mp3" | "m4a" | "flac") {
            args.extend([
                "-i".to_string(),
                cp.to_string_lossy().to_string(),
                "-map".to_string(),
                "0:a:0".to_string(),
                "-map".to_string(),
                "1:v:0".to_string(),
                "-c:v".to_string(),
                "mjpeg".to_string(),
                "-disposition:v:0".to_string(),
                "attached_pic".to_string(),
            ]);
        } else {
            args.push("-vn".to_string());
        }
    } else {
        args.push("-vn".to_string());
    }

    let mut filters = Vec::new();
    if let Some(trim) = &job.trim {
        let start = if trim.start.is_finite() {
            trim.start
        } else {
            0.0
        };
        let end = if trim.end.is_finite() { trim.end } else { 0.0 };
        let length = (end - start).max(0.0);
        let fade_in = job.fade_in.unwrap_or(0.0).min(length / 2.0);
        let fade_out = job.fade_out.unwrap_or(0.0).min(length / 2.0);
        filters.push(format!("atrim=start={start}:end={end}"));
        filters.push("asetpts=PTS-STARTPTS".to_string());
        if fade_in > 0.0 {
            filters.push(format!("afade=t=in:st=0:d={fade_in}"));
        }
        if fade_out > 0.0 {
            filters.push(format!("afade=t=out:st={}:d={fade_out}", length - fade_out));
        }
    }
    if !filters.is_empty() {
        args.push("-af".to_string());
        args.push(filters.join(","));
    }

    args.extend([
        "-map_metadata".to_string(),
        "-1".to_string(),
        "-c:a".to_string(),
        codec.to_string(),
    ]);

    if job.settings.as_ref().map(|s| s.metadata).unwrap_or(false) {
        let title_val = job.track.as_deref().unwrap_or(&job.title);
        let pairs: [(&str, Option<&str>); 4] = [
            ("title", Some(title_val)),
            ("artist", job.artist.as_deref()),
            ("album", job.album.as_deref()),
            ("comment", job.url.as_deref()),
        ];
        for (tag, val) in pairs {
            if let Some(v) = val {
                if !v.is_empty() {
                    args.push("-metadata".to_string());
                    args.push(format!("{tag}={v}"));
                }
            }
        }
    }

    if job.format == "flac" {
        args.push("-sample_fmt".to_string());
        args.push(if quality == "24" { "s32" } else { "s16" }.to_string());
    } else if job.format != "wav" {
        args.push("-b:a".to_string());
        args.push(format!("{quality}k"));
    }

    args.push(output.to_string_lossy().to_string());
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_urls() {
        let ok = validate("https://youtu.be/dQw4w9WgXcQ", None, "mp3", "320").unwrap();
        assert_eq!(ok.url, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!(ok.service, "youtube");
        assert!(validate("https://soundcloud.com/artist/sets/playlist", None, "mp3", "320").is_err());
        assert!(validate("https://soundcloud.com/artist/track-name", Some("soundcloud"), "flac", "24").is_ok());
    }
}
