use crate::db::MusicDb;
use crate::models::{
    AlternateSource, EntityIdentity, IdentityLink, MigrationRunRecord, Track,
};
use crate::utils::artist_search::{artist_key, fold_yo};
use crate::utils::now_ms;
use anyhow::{anyhow, Result};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

pub const IDENTITY_ALGO_VERSION: &str = "1.1.7-v1";

static CLEAN_PARENS_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\s*[\(\[][^)\]]*[\)\]]").unwrap()
});
static CLEAN_DASH_SUFFIX_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\s*[-–—]\s*(?:remaster(?:ed)?|deluxe|bonus|explicit|clean|radio\s+edit|single\s+version|album\s+version|original\s+mix|live|acoustic|remix|cover|instrumental|slowed|sped\s+up|speed\s+up|nightcore|demo|кавер|лайв|ремикс|акустика|демо|минус(?:овка)?|инструментал|замедл\S*|ускор\S*).*$",
    )
    .unwrap()
});
static FEAT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring|при\s+уч\.?)\s+.*$").unwrap()
});
static PLUS_COLLAB_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\s+\+\s*\S.*$").unwrap()
});
static REUPLOAD_ACCOUNT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:^|[\s_\-\.\(\)\[\]/])(reupload|re-upload|unreleased|unrelease|unreal|leak|leaked|archive|fan|fanpage|fanatka|mirror|backup|слив|перезалив|анрелиз|фанат)(?:$|[\s_\-\.\(\)\[\]/])")
        .unwrap()
});
static ISRC_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Z]{2}[A-Z0-9]{3}\d{7}$").unwrap());
static LH3_DIM_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"=w(\d+)-h(\d+)").unwrap());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionKind {
    Original,
    Live,
    Remix,
    Cover,
    Instrumental,
    Slowed,
    SpedUp,
    Acoustic,
    Demo,
    RadioEdit,
}

impl VersionKind {
    pub fn as_tag(self) -> Option<&'static str> {
        match self {
            VersionKind::Original => None,
            VersionKind::Live => Some("live"),
            VersionKind::Remix => Some("remix"),
            VersionKind::Cover => Some("cover"),
            VersionKind::Instrumental => Some("instrumental"),
            VersionKind::Slowed => Some("slowed"),
            VersionKind::SpedUp => Some("sped_up"),
            VersionKind::Acoustic => Some("acoustic"),
            VersionKind::Demo => Some("demo"),
            VersionKind::RadioEdit => Some("radio_edit"),
        }
    }

    pub fn label_ru(self) -> Option<&'static str> {
        match self {
            VersionKind::Original => None,
            VersionKind::Live => Some("Live"),
            VersionKind::Remix => Some("Remix"),
            VersionKind::Cover => Some("Cover"),
            VersionKind::Instrumental => Some("Instrumental"),
            VersionKind::Slowed => Some("Slowed"),
            VersionKind::SpedUp => Some("Sped Up"),
            VersionKind::Acoustic => Some("Acoustic"),
            VersionKind::Demo => Some("Demo"),
            VersionKind::RadioEdit => Some("Radio Edit"),
        }
    }
}

pub fn normalize_text(s: &str) -> String {
    let folded = fold_yo(s).to_lowercase();
    let mut out = String::with_capacity(folded.len());
    let mut prev_space = true;
    for ch in folded.nfkd() {
        if unicode_normalization::char::is_combining_mark(ch) {
            continue;
        }
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

pub fn normalize_isrc(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if ISRC_RE.is_match(&cleaned) {
        Some(cleaned)
    } else {
        None
    }
}

fn contains_phrase(padded: &str, phrase: &str) -> bool {
    let norm = normalize_text(phrase);
    if norm.is_empty() {
        return false;
    }
    padded.contains(&format!(" {norm} "))
}

/// Classify the recording version from title (and optional extra descriptors).
/// Distinguishes studio original vs live, remix, cover, instrumental, slowed,
/// sped up / nightcore, acoustic, demo / snippet, and radio edit in both RU & EN.
pub fn classify_version(title: &str) -> VersionKind {
    let norm = normalize_text(title);
    if norm.is_empty() {
        return VersionKind::Original;
    }
    let padded = format!(" {norm} ");

    // Order matters: cover / slowed / sped_up / instrumental / remix / live / acoustic / demo / radio_edit
    const COVER_PHRASES: &[&str] = &[
        "cover",
        "кавер",
        "tribute",
        "трибьют",
        "originally performed",
        "made famous by",
        "piano cover",
        "guitar cover",
    ];
    if COVER_PHRASES.iter().any(|p| contains_phrase(&padded, p)) {
        return VersionKind::Cover;
    }

    const SLOWED_PHRASES: &[&str] = &[
        "slowed",
        "slowed reverb",
        "slowed down",
        "chopped and screwed",
        "замедленная",
        "замедленный",
        "замедлено",
        "слоу",
    ];
    if SLOWED_PHRASES.iter().any(|p| contains_phrase(&padded, p))
        || norm.contains("замедл")
    {
        return VersionKind::Slowed;
    }

    const SPED_UP_PHRASES: &[&str] = &[
        "sped up",
        "speed up",
        "nightcore",
        "найткор",
        "ускоренная",
        "ускоренный",
        "ускорено",
    ];
    if SPED_UP_PHRASES.iter().any(|p| contains_phrase(&padded, p))
        || norm.contains("ускор")
    {
        return VersionKind::SpedUp;
    }

    const INSTRUMENTAL_PHRASES: &[&str] = &[
        "instrumental",
        "инструментал",
        "инструментальная",
        "karaoke",
        "караоке",
        "minus one",
        "минусовка",
        "минус",
        "без слов",
        "backing track",
        "type beat",
        "8d audio",
        "8d",
    ];
    if INSTRUMENTAL_PHRASES
        .iter()
        .any(|p| contains_phrase(&padded, p))
    {
        return VersionKind::Instrumental;
    }

    const REMIX_PHRASES: &[&str] = &[
        "remix",
        "ремикс",
        "rmx",
        "bootleg",
        "бутлег",
        "rework",
        "mashup",
        "мэшап",
        "vip mix",
        "club mix",
        "phonk remix",
        "hardstyle",
    ];
    if REMIX_PHRASES.iter().any(|p| contains_phrase(&padded, p)) {
        return VersionKind::Remix;
    }

    const LIVE_PHRASES: &[&str] = &[
        "live",
        "лайв",
        "концерт",
        "concert",
        "live session",
        "live version",
        "live at",
        "live in",
        "live from",
        "на концерте",
    ];
    if LIVE_PHRASES.iter().any(|p| contains_phrase(&padded, p)) {
        return VersionKind::Live;
    }

    const ACOUSTIC_PHRASES: &[&str] = &[
        "acoustic",
        "акустика",
        "акустическая",
        "акустический",
        "unplugged",
    ];
    if ACOUSTIC_PHRASES.iter().any(|p| contains_phrase(&padded, p)) {
        return VersionKind::Acoustic;
    }

    const DEMO_PHRASES: &[&str] = &[
        "demo",
        "демо",
        "snippet",
        "сниппет",
        "rough mix",
        "unreleased",
        "черновик",
    ];
    if DEMO_PHRASES.iter().any(|p| contains_phrase(&padded, p)) {
        return VersionKind::Demo;
    }

    const RADIO_PHRASES: &[&str] = &["radio edit", "clean version", "censored"];
    if RADIO_PHRASES.iter().any(|p| contains_phrase(&padded, p)) {
        return VersionKind::RadioEdit;
    }

    VersionKind::Original
}

/// Strictly require identical version classification so studio originals, live takes,
/// remixes, covers, slowed/sped-up, instrumentals, acoustics, and demos stay separate.
pub fn versions_compatible(a: VersionKind, b: VersionKind) -> bool {
    a == b
}

/// Extract normalized base composition title stripped of version/remaster/feat decorations.
pub fn normalized_base_title(title: &str) -> String {
    let no_parens = CLEAN_PARENS_RE.replace_all(title, " ");
    let no_dash = CLEAN_DASH_SUFFIX_RE.replace(&no_parens, "");
    let no_feat = FEAT_RE.replace(&no_dash, "");
    let candidate = if let Some(m) = PLUS_COLLAB_RE.find(&no_feat) {
        let prefix = no_feat[..m.start()].trim();
        if prefix.chars().filter(|c| c.is_alphanumeric()).count() >= 2 {
            prefix
        } else {
            no_feat.as_ref()
        }
    } else {
        no_feat.as_ref()
    };
    let norm = normalize_text(candidate);
    if norm.is_empty() {
        normalize_text(title)
    } else {
        norm
    }
}

/// Compare two titles for same-master equivalence, including SoundCloud `title/producer` suffixes
/// when the left-hand base title is substantive (>= 4 alphanumeric chars).
pub fn titles_match_for_master(a_raw: &str, b_raw: &str) -> bool {
    let base_a = normalized_base_title(a_raw);
    let base_b = normalized_base_title(b_raw);
    if base_a.is_empty() || base_b.is_empty() {
        return false;
    }
    if base_a == base_b {
        return true;
    }
    let compact_a: String = base_a.chars().filter(|c| !c.is_whitespace()).collect();
    let compact_b: String = base_b.chars().filter(|c| !c.is_whitespace()).collect();
    if compact_a.chars().count() >= 4 && compact_a == compact_b {
        return true;
    }
    let slash_prefix = |raw: &str| -> Option<String> {
        let (left, right) = raw.split_once('/')?;
        let r = right.trim();
        if r.is_empty() || r.split_whitespace().count() > 2 {
            return None;
        }
        let norm_left = normalized_base_title(left);
        if norm_left.chars().filter(|c| c.is_alphanumeric()).count() >= 4 {
            Some(norm_left)
        } else {
            None
        }
    };
    if let Some(pa) = slash_prefix(a_raw) {
        if pa == base_b {
            return true;
        }
    }
    if let Some(pb) = slash_prefix(b_raw) {
        if pb == base_a {
            return true;
        }
    }
    false
}

pub fn split_artist_names(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let replaced = raw
        .replace(" feat. ", ", ")
        .replace(" ft. ", ", ")
        .replace(" featuring ", ", ")
        .replace(" при уч. ", ", ")
        .replace(" & ", ", ")
        .replace(" + ", ", ")
        .replace(" x ", ", ")
        .replace(" X ", ", ")
        .replace(" × ", ", ");
    for part in replaced.split([',', ';', '/']) {
        let k = artist_key(part.trim().trim_start_matches('+'));
        if !k.is_empty() && !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

pub fn track_contributor_keys(track: &Track) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for c in &track.contributors {
        for k in split_artist_names(&c.name) {
            set.insert(k);
        }
    }
    if set.is_empty() {
        for k in split_artist_names(&track.artist) {
            set.insert(k);
        }
    }
    set
}

pub fn source_display_label(source: &str) -> String {
    match source {
        "yandex" => "Яндекс Музыка",
        "youtube" | "ytmusic" => "YouTube Music",
        "itunes" => "Apple Music",
        "soundcloud" => "SoundCloud",
        "deezer" => "Deezer",
        "local" => "Локальный файл",
        _ => "Каталог",
    }
    .to_string()
}

pub fn native_id_from_track_id(track_id: &str) -> (String, String) {
    if let Some(rest) = track_id.strip_prefix("ym:") {
        ("yandex".into(), rest.into())
    } else if let Some(rest) = track_id.strip_prefix("it:") {
        ("itunes".into(), rest.into())
    } else if let Some(rest) = track_id.strip_prefix("yt:") {
        ("ytmusic".into(), rest.into())
    } else if let Some(rest) = track_id.strip_prefix("sc:") {
        ("soundcloud".into(), rest.into())
    } else if let Some(rest) = track_id.strip_prefix("dz:") {
        ("deezer".into(), rest.into())
    } else {
        ("local".into(), track_id.into())
    }
}

pub fn canonical_recording_id(track: &Track) -> String {
    if let Some(isrc) = normalize_isrc(&track.isrc) {
        return format!("isrc:{isrc}");
    }
    let contributors = track_contributor_keys(track)
        .into_iter()
        .collect::<Vec<_>>()
        .join("|");
    let base = normalized_base_title(&track.title);
    let ver = classify_version(&track.title).as_tag().unwrap_or("orig");
    let mut hasher = Sha256::new();
    hasher.update(format!("{contributors}::{base}::{ver}").as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("rec:{}", &digest[..16])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchEvidence {
    pub confidence: f64,
    pub canonical_id: String,
    pub reasons: Vec<String>,
}

/// Evaluate whether two catalog track records represent the exact same master recording.
/// Uses ISRC when present; otherwise requires matching contributors, base title,
/// compatible version, and close duration (<= 4s). Never merges unverified uploads
/// into official recordings, and never merges different versions.
pub fn match_same_master(a: &Track, b: &Track) -> Option<MatchEvidence> {
    if a.id.is_empty() || b.id.is_empty() {
        return None;
    }
    if a.id == b.id {
        return Some(MatchEvidence {
            confidence: 1.0,
            canonical_id: canonical_recording_id(a),
            reasons: vec!["same_id".into()],
        });
    }
    let tier_a = a.release_tier.as_deref().unwrap_or("official");
    let tier_b = b.release_tier.as_deref().unwrap_or("official");
    if (tier_a == "unverified") != (tier_b == "unverified") {
        return None;
    }
    let ver_a = classify_version(&a.title);
    let ver_b = classify_version(&b.title);
    if !versions_compatible(ver_a, ver_b) {
        return None;
    }

    // 1) Strongest signal: matching valid ISRC
    if let (Some(ia), Some(ib)) = (normalize_isrc(&a.isrc), normalize_isrc(&b.isrc)) {
        if ia == ib {
            let dur_ok = a.duration_sec <= 0.0
                || b.duration_sec <= 0.0
                || (a.duration_sec - b.duration_sec).abs() <= 10.0;
            if dur_ok {
                return Some(MatchEvidence {
                    confidence: 0.99,
                    canonical_id: format!("isrc:{ia}"),
                    reasons: vec![format!("isrc:{ia}"), "version_compatible".into()],
                });
            }
        } else {
            // Different valid ISRCs indicate distinct master recordings unless same single/album reissue?
            // Wait: reissues sometimes keep same ISRC; distinct valid ISRCs are usually distinct masters.
            return None;
        }
    }

    // 2) Multi-field matching without ISRC
    if !titles_match_for_master(&a.title, &b.title) {
        return None;
    }

    let ca = track_contributor_keys(a);
    let cb = track_contributor_keys(b);
    if ca.is_empty() || cb.is_empty() {
        return None;
    }
    let primary_a = artist_key(&a.artist);
    let primary_b = artist_key(&b.artist);
    let shared: usize = ca.intersection(&cb).count();
    let contributors_match = (ca == cb)
        || (!primary_a.is_empty() && primary_a == primary_b && shared > 0)
        || (shared == ca.len().min(cb.len()) && shared >= 1);
    if !contributors_match {
        return None;
    }

    // Duration check: both durations must be known and within 4 seconds
    if a.duration_sec <= 0.0 || b.duration_sec <= 0.0 {
        return None;
    }
    let dur_diff = (a.duration_sec - b.duration_sec).abs();
    if dur_diff > 4.0 {
        return None;
    }

    let mut reasons = vec![
        "base_title_exact".to_string(),
        "contributors_match".to_string(),
        format!("duration_diff_{:.1}s", dur_diff),
        format!("version_{}", ver_a.as_tag().unwrap_or("original")),
    ];
    let mut conf = if dur_diff <= 2.0 { 0.91 } else { 0.86 };

    let alb_a = normalize_text(&a.album);
    let alb_b = normalize_text(&b.album);
    if !alb_a.is_empty() && !alb_b.is_empty() {
        if alb_a == alb_b || alb_a.contains(&alb_b) || alb_b.contains(&alb_a) {
            conf = (conf + 0.06_f64).min(0.97);
            reasons.push("album_match".into());
        } else if dur_diff > 2.5 {
            // Different albums AND noticeable duration gap -> stay conservative
            return None;
        }
    }

    let canonical_id = if let Some(isrc) = normalize_isrc(&a.isrc).or_else(|| normalize_isrc(&b.isrc)) {
        format!("isrc:{isrc}")
    } else {
        canonical_recording_id(a)
    };

    Some(MatchEvidence {
        confidence: conf,
        canonical_id,
        reasons,
    })
}

fn track_to_alt_source(t: &Track) -> AlternateSource {
    let video_id = t
        .id
        .strip_prefix("yt:")
        .map(|s| s.to_string())
        .unwrap_or_default();
    AlternateSource {
        id: t.id.clone(),
        source: t.source.clone(),
        source_label: t
            .source_label
            .clone()
            .unwrap_or_else(|| source_display_label(&t.source)),
        source_url: t.source_url.clone(),
        video_id,
        duration_sec: t.duration_sec,
        uploader: t.uploader.clone().unwrap_or_default(),
        playable: t.playable.unwrap_or(true),
        isrc: t.isrc.clone(),
    }
}

pub fn catalog_source_rank(source: &str) -> i32 {
    match source.to_ascii_lowercase().as_str() {
        "yandex" => 100,
        "youtube" | "ytmusic" => 80,
        "soundcloud" => 70,
        "itunes" | "apple" => 60,
        "deezer" => 40,
        "local" => 90,
        _ => 10,
    }
}

pub fn is_letterboxed_video_thumb(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    (lower.contains("i.ytimg.com/") || lower.contains("img.youtube.com/"))
        && (lower.contains("/hqdefault.")
            || lower.contains("/sddefault.")
            || lower.contains("/default.")
            || lower.contains("/0.jpg"))
}

pub fn cover_quality_rank(url: &str, source: &str) -> i32 {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with('/') || lower.starts_with("data:") {
        return 92;
    }
    if lower.contains("avatars.yandex.net/") {
        return 100;
    }
    if lower.contains("i.ytimg.com/") || lower.contains("img.youtube.com/") {
        return if lower.contains("/maxresdefault.") {
            30
        } else {
            15
        };
    }
    if lower.contains("googleusercontent.com/") || lower.contains("ggpht.com/") {
        if let Some(caps) = LH3_DIM_RE.captures(&lower) {
            let w: i32 = caps.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
            let h: i32 = caps.get(2).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
            if w > 0 && h > 0 && (w - h).abs() > 8 {
                return 45;
            }
        }
        return 85;
    }
    if lower.contains("mzstatic.com/") {
        return 82;
    }
    if lower.contains("sndcdn.com/") {
        return 78;
    }
    if lower.contains("dzcdn.net/") {
        return 74;
    }
    if source.eq_ignore_ascii_case("yandex") {
        95
    } else {
        50
    }
}

pub fn pick_best_cover(current: &str, current_src: &str, candidate: &str, cand_src: &str) -> String {
    if cover_quality_rank(candidate, cand_src) > cover_quality_rank(current, current_src) {
        candidate.trim().to_string()
    } else {
        current.trim().to_string()
    }
}

fn source_priority(t: &Track) -> i32 {
    let playable_bonus = if t.playable.unwrap_or(true) { 200 } else { 0 };
    let tier_bonus = match t.release_tier.as_deref() {
        Some("unverified") => -150,
        Some("rare") => 10,
        _ => 40,
    };
    playable_bonus + tier_bonus + catalog_source_rank(&t.source)
}

/// Collapse identical master recordings across catalog providers into one row
/// carrying `alternate_sources` for user source choice, while keeping different
/// versions (live, remix, cover, slowed, sped up, instrumental, acoustic, demo)
/// and unverified uploads completely separate.
/// Always promotes the highest-priority catalog source (Yandex > YouTube Music > SoundCloud > Apple Music)
/// when both recordings are playable, and picks the best non-letterboxed square artwork.
pub fn collapse_same_master_tracks(tracks: Vec<Track>) -> Vec<Track> {
    let mut groups: Vec<Track> = Vec::with_capacity(tracks.len());
    for mut cand in tracks {
        if cand.id.is_empty() {
            continue;
        }
        if cand.source_label.is_none() {
            cand.source_label = Some(source_display_label(&cand.source));
        }
        let ver = classify_version(&cand.title);
        if cand.version_tag.is_none() {
            cand.version_tag = ver.as_tag().map(|s| s.to_string());
        }
        if cand.canonical_id.is_none() {
            cand.canonical_id = Some(canonical_recording_id(&cand));
        }

        let mut merged_into = None;
        for (idx, primary) in groups.iter().enumerate() {
            if primary.id == cand.id {
                merged_into = Some((idx, true));
                break;
            }
            if match_same_master(primary, &cand).is_some() {
                merged_into = Some((idx, false));
                break;
            }
        }

        if let Some((idx, exact_same_id)) = merged_into {
            if exact_same_id {
                continue;
            }
            let primary = &mut groups[idx];
            if primary.alternate_sources.is_empty() {
                primary.alternate_sources.push(track_to_alt_source(primary));
            }
            let alt = track_to_alt_source(&cand);
            if !primary
                .alternate_sources
                .iter()
                .any(|s| s.id == alt.id || (s.source == alt.source && !alt.source.is_empty()))
            {
                primary.alternate_sources.push(alt);
            }
            let best_cover = pick_best_cover(
                &primary.cover_url,
                &primary.source,
                &cand.cover_url,
                &cand.source,
            );
            let best_isrc = if !primary.isrc.is_empty() {
                primary.isrc.clone()
            } else {
                cand.isrc.clone()
            };
            let best_canon = normalize_isrc(&best_isrc)
                .map(|isrc| format!("isrc:{isrc}"))
                .or_else(|| primary.canonical_id.clone())
                .or_else(|| cand.canonical_id.clone());

            let promote_cand = source_priority(&cand) > source_priority(primary);
            if promote_cand {
                let mut alts = std::mem::take(&mut primary.alternate_sources);
                if let Some(pos) = alts.iter().position(|s| s.id == cand.id) {
                    let item = alts.remove(pos);
                    alts.insert(0, item);
                }
                if cand.album.is_empty() && !primary.album.is_empty() {
                    cand.album = primary.album.clone();
                    if cand.album_id == 0 {
                        cand.album_id = primary.album_id;
                    }
                }
                if cand.contributors.is_empty() && !primary.contributors.is_empty() {
                    cand.contributors = primary.contributors.clone();
                }
                *primary = cand;
                primary.alternate_sources = alts;
            } else {
                if primary.album.is_empty() && !cand.album.is_empty() {
                    primary.album = cand.album.clone();
                    if primary.album_id == 0 {
                        primary.album_id = cand.album_id;
                    }
                }
                if primary.contributors.is_empty() && !cand.contributors.is_empty() {
                    primary.contributors = cand.contributors.clone();
                }
            }
            primary.cover_url = best_cover;
            primary.isrc = best_isrc;
            primary.canonical_id = best_canon;
            if primary.alternate_sources.len() > 2 {
                let head = primary.alternate_sources.remove(0);
                primary.alternate_sources.sort_by(|a, b| {
                    catalog_source_rank(&b.source).cmp(&catalog_source_rank(&a.source))
                });
                primary.alternate_sources.insert(0, head);
            }
        } else {
            groups.push(cand);
        }
    }
    groups
}

/// Candidate artist profile for cross-service identity confirmation.
#[derive(Debug, Clone, Default)]
pub struct ArtistIdentityProfile {
    pub service: String,
    pub native_id: String,
    pub encoded_id: i64,
    pub name: String,
    pub external_urls: Vec<String>,
    pub trusted_outgoing_urls: Vec<String>,
    pub tracks: Vec<Track>,
    pub album_titles: Vec<String>,
    pub verified: bool,
    pub followers: Option<u64>,
    pub monthly_listeners: Option<u64>,
}

pub fn is_reupload_account_hint(name: &str, url: &str) -> bool {
    if REUPLOAD_ACCOUNT_RE.is_match(name) || REUPLOAD_ACCOUNT_RE.is_match(url) {
        return true;
    }
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.to_ascii_lowercase().contains("soundcloud.com/") {
        if let Some(slug) = trimmed.rsplit('/').next() {
            if let Some((_, digits)) = slug.rsplit_once('-') {
                if digits.len() >= 6 && digits.chars().all(|c| c.is_ascii_digit()) {
                    return true;
                }
            }
        }
    }
    false
}

fn norm_external_url(u: &str) -> String {
    let base = u
        .trim()
        .split('?')
        .next()
        .unwrap_or("")
        .split('#')
        .next()
        .unwrap_or("")
        .trim_end_matches('/')
        .to_ascii_lowercase()
        .replace("http://", "https://")
        .replace("://www.", "://")
        .replace("://m.", "://")
        .replace("://vk.com/", "://vk.ru/");
    if base.starts_with("https://") {
        base
    } else {
        String::new()
    }
}

fn url_targets_profile(url: &str, target: &ArtistIdentityProfile) -> bool {
    let u = norm_external_url(url);
    if u.is_empty() {
        return false;
    }
    if !target.native_id.is_empty() {
        let nid = target.native_id.to_ascii_lowercase();
        let right_host = match target.service.as_str() {
            "yandex" => u.contains("music.yandex."),
            "ytmusic" | "youtube" => u.contains("youtube.com"),
            "soundcloud" => u.contains("soundcloud.com"),
            "itunes" | "apple" => u.contains("music.apple.com"),
            _ => false,
        };
        if right_host && u.contains(&nid) {
            return true;
        }
    }
    for tu in &target.external_urls {
        let nt = norm_external_url(tu);
        if !nt.is_empty()
            && nt == u
            && (nt.contains("soundcloud.com/")
                || nt.contains("music.yandex.")
                || nt.contains("youtube.com/")
                || nt.contains("music.apple.com/"))
        {
            return true;
        }
    }
    false
}

/// Evaluate cross-service artist identity link strictly by proof.
/// NEVER merges artists by name or substring alone — requires authoritative direct links,
/// shared ISRCs, or overlapping verified recordings/discography, while rejecting fan reupload accounts.
pub fn evaluate_artist_link(
    left: &ArtistIdentityProfile,
    right: &ArtistIdentityProfile,
) -> Option<IdentityLink> {
    if left.service == right.service && left.native_id == right.native_id {
        return None;
    }
    let left_key = format!("{}:{}", left.service, left.native_id);
    let right_key = format!("{}:{}", right.service, right.native_id);
    let mut evidence: Vec<String> = Vec::new();
    let mut confidence = 0.0f64;

    // 1) Authoritative direct cross-service profile link (e.g., Yandex official links -> SoundCloud/YouTube)
    let mut has_authoritative_direct_link = false;
    let is_authoritative = |p: &ArtistIdentityProfile| {
        matches!(p.service.as_str(), "yandex" | "ytmusic" | "itunes") || p.verified
    };
    if is_authoritative(left) {
        for u in left.trusted_outgoing_urls.iter().chain(left.external_urls.iter()) {
            if url_targets_profile(u, right) {
                evidence.push(format!("direct_profile_ref:{}", norm_external_url(u)));
                confidence = confidence.max(0.98);
                has_authoritative_direct_link = true;
            }
        }
    }
    if is_authoritative(right) {
        for u in right.trusted_outgoing_urls.iter().chain(right.external_urls.iter()) {
            if url_targets_profile(u, left) {
                evidence.push(format!("direct_profile_ref:{}", norm_external_url(u)));
                confidence = confidence.max(0.98);
                has_authoritative_direct_link = true;
            }
        }
    }

    // 2) Shared valid ISRC between tracks of both artists
    let left_isrcs: HashSet<String> = left
        .tracks
        .iter()
        .filter_map(|t| normalize_isrc(&t.isrc))
        .collect();
    let mut shared_isrcs = Vec::new();
    for t in &right.tracks {
        if let Some(isrc) = normalize_isrc(&t.isrc) {
            if left_isrcs.contains(&isrc) && !shared_isrcs.contains(&isrc) {
                shared_isrcs.push(isrc);
            }
        }
    }
    if !shared_isrcs.is_empty() {
        for isrc in shared_isrcs.iter().take(4) {
            evidence.push(format!("shared_isrc:{isrc}"));
        }
        confidence = confidence.max(0.96);
    }

    // Guard against unverified SoundCloud fan/reupload/archive accounts when there is no
    // authoritative direct link from the primary catalog and no shared distributor ISRC.
    let reject_unverified_sc = |sc: &ArtistIdentityProfile, other: &ArtistIdentityProfile| -> bool {
        if sc.service != "soundcloud" || sc.verified || has_authoritative_direct_link || !shared_isrcs.is_empty() {
            return false;
        }
        let any_reupload = is_reupload_account_hint(&sc.name, "")
            || sc.external_urls.iter().any(|u| {
                u.to_ascii_lowercase().contains("soundcloud.com/")
                    && is_reupload_account_hint("", u)
            });
        if any_reupload {
            return true;
        }
        if let (Some(other_ml), Some(sc_followers)) = (other.monthly_listeners, sc.followers) {
            if other_ml >= 100_000 && sc_followers < 1_000 {
                return true;
            }
        }
        false
    };
    if reject_unverified_sc(left, right) || reject_unverified_sc(right, left) {
        return None;
    }

    // 3) Shared external social URL (e.g., official Telegram / VK / site listed on both profiles)
    let left_urls: HashSet<String> = left
        .trusted_outgoing_urls
        .iter()
        .chain(left.external_urls.iter())
        .map(|u| norm_external_url(u))
        .filter(|u| !u.is_empty())
        .collect();
    let right_urls: HashSet<String> = right
        .trusted_outgoing_urls
        .iter()
        .chain(right.external_urls.iter())
        .map(|u| norm_external_url(u))
        .filter(|u| !u.is_empty())
        .collect();
    for u in &left_urls {
        if right_urls.contains(u) {
            evidence.push(format!("shared_external_url:{u}"));
            confidence = confidence.max(0.95);
        }
    }

    // 4) Shared discography: exact normalized artist key PLUS >=2 overlapping verified tracks
    //    (same base title + compatible version + duration <= 4s) OR >=1 shared album + >=1 shared track,
    //    OR shared albums + matching titles when one side omits duration metadata (e.g. YTM artist browse).
    let key_l = artist_key(&left.name);
    let key_r = artist_key(&right.name);
    let name_exact = !key_l.is_empty() && key_l == key_r;
    if name_exact {
        let mut matched_with_dur = HashSet::new();
        let mut matched_any = HashSet::new();
        let left_has_any_dur = left.tracks.iter().any(|t| t.duration_sec > 0.0);
        let right_has_any_dur = right.tracks.iter().any(|t| t.duration_sec > 0.0);
        for tl in &left.tracks {
            if tl.release_tier.as_deref() == Some("unverified") {
                continue;
            }
            let bl = normalized_base_title(&tl.title);
            let vl = classify_version(&tl.title);
            if bl.is_empty() {
                continue;
            }
            for tr in &right.tracks {
                if tr.release_tier.as_deref() == Some("unverified") {
                    continue;
                }
                if !titles_match_for_master(&tl.title, &tr.title)
                    || !versions_compatible(vl, classify_version(&tr.title))
                {
                    continue;
                }
                if tl.duration_sec > 0.0 && tr.duration_sec > 0.0 {
                    if (tl.duration_sec - tr.duration_sec).abs() <= 4.0 {
                        matched_with_dur.insert(bl.clone());
                        matched_any.insert(bl.clone());
                    }
                } else if bl.chars().count() >= 3 {
                    matched_any.insert(bl.clone());
                }
            }
        }

        let left_albums: HashSet<String> = left
            .album_titles
            .iter()
            .map(|a| normalize_text(a))
            .filter(|a| a.len() >= 3)
            .collect();
        let shared_albums: Vec<String> = right
            .album_titles
            .iter()
            .map(|a| normalize_text(a))
            .filter(|a| !a.is_empty() && left_albums.contains(a))
            .collect();

        // Extra guard for unverified small SoundCloud accounts vs multi-million-listener artists
        // when there is no direct link, no shared ISRC, and no shared official social URL:
        // require stronger discography overlap (>= 4 shared tracks).
        let unverified_small_sc = |sc: &ArtistIdentityProfile, other: &ArtistIdentityProfile| {
            sc.service == "soundcloud"
                && !sc.verified
                && !has_authoritative_direct_link
                && shared_isrcs.is_empty()
                && evidence.is_empty()
                && other.monthly_listeners.unwrap_or(0) >= 1_000_000
                && sc.followers.unwrap_or(0) < 20_000
        };
        let min_shared_tracks =
            if unverified_small_sc(left, right) || unverified_small_sc(right, left) {
                4
            } else {
                2
            };

        if matched_with_dur.len() >= min_shared_tracks {
            evidence.push(format!("shared_tracks:{}", matched_with_dur.len()));
            confidence = confidence.max(0.91);
        } else if !shared_albums.is_empty() && !matched_with_dur.is_empty() && min_shared_tracks <= 2 {
            evidence.push(format!(
                "shared_album_and_track:{}+{}",
                shared_albums.len(),
                matched_with_dur.len()
            ));
            confidence = confidence.max(0.87);
        } else if shared_albums.len() >= 2 && matched_any.len() >= 2 {
            evidence.push(format!(
                "shared_albums_and_titles:{}+{}",
                shared_albums.len(),
                matched_any.len()
            ));
            confidence = confidence.max(0.92);
        } else if !shared_albums.is_empty() && matched_any.len() >= 3 {
            evidence.push(format!(
                "shared_album_and_titles:{}+{}",
                shared_albums.len(),
                matched_any.len()
            ));
            confidence = confidence.max(0.89);
        } else if is_authoritative(left)
            && is_authoritative(right)
            && (!left_has_any_dur || !right_has_any_dur)
            && matched_any.len() >= 3
        {
            evidence.push(format!("shared_titles_no_dur:{}", matched_any.len()));
            confidence = confidence.max(0.88);
        }
    }

    if confidence < 0.85 || evidence.is_empty() {
        return None;
    }

    let mut pair = [left_key.clone(), right_key.clone()];
    pair.sort();
    let mut hasher = Sha256::new();
    hasher.update(format!("artist::{}::{}", pair[0], pair[1]).as_bytes());
    let canonical_id = format!("art:{}", &hex::encode(hasher.finalize())[..16]);

    Some(IdentityLink {
        entity_type: "artist".into(),
        left_key: pair[0].clone(),
        right_key: pair[1].clone(),
        canonical_id,
        confidence,
        evidence_json: serde_json::to_string(&evidence).unwrap_or_else(|_| "[]".into()),
        algo_version: IDENTITY_ALGO_VERSION.into(),
        created_at: now_ms(),
    })
}

// --- Lossless, Reversible, Idempotent Library Migration ---

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationExactMatch {
    pub left_track_id: String,
    pub right_track_id: String,
    pub canonical_id: String,
    pub confidence: f64,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationAmbiguousCase {
    pub entity_type: String,
    pub left_id: String,
    pub right_id: String,
    pub label: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationDuplicateGroup {
    pub canonical_id: String,
    pub title: String,
    pub artist: String,
    pub track_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationDryRunReport {
    pub algo_version: String,
    pub total_tracks: usize,
    pub by_source: HashMap<String, usize>,
    pub followed_artists_count: usize,
    pub saved_albums_count: usize,
    pub playlists_count: usize,
    pub new_identities_count: usize,
    pub existing_identities_count: usize,
    pub new_links_count: usize,
    pub exact_matches: Vec<MigrationExactMatch>,
    pub ambiguous_cases: Vec<MigrationAmbiguousCase>,
    pub duplicates: Vec<MigrationDuplicateGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationApplyResult {
    pub run_id: String,
    pub status: String,
    pub idempotent_noop: bool,
    pub backup_path: String,
    pub identities_added: usize,
    pub links_added: usize,
    pub report: MigrationDryRunReport,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct RecordedChange {
    kind: String, // "identity" | "link"
    entity_type: String,
    a: String,
    b: String,
}

/// Inspect the library and produce a full dry-run migration report with zero writes.
pub fn dry_run_library_migration(db: &MusicDb) -> MigrationDryRunReport {
    let tracks = db.get_all_tracks();
    let followed = db.get_followed_artists();
    let saved_albums = db.get_saved_albums();
    let playlists = db.get_playlists();

    let mut by_source: HashMap<String, usize> = HashMap::new();
    let mut new_identities_count = 0usize;
    let mut existing_identities_count = 0usize;

    for t in &tracks {
        *by_source.entry(t.source.clone()).or_insert(0) += 1;
        let (svc, native) = native_id_from_track_id(&t.id);
        if db.get_entity_identity("track", &svc, &native).is_some() {
            existing_identities_count += 1;
        } else {
            new_identities_count += 1;
        }
    }

    // Group candidate tracks by normalized base title to find exact matches, duplicates & ambiguous cases
    let mut by_base_title: HashMap<String, Vec<&Track>> = HashMap::new();
    for t in &tracks {
        let base = normalized_base_title(&t.title);
        if !base.is_empty() {
            by_base_title.entry(base).or_default().push(t);
        }
    }

    let mut exact_matches: Vec<MigrationExactMatch> = Vec::new();
    let mut ambiguous_cases: Vec<MigrationAmbiguousCase> = Vec::new();
    let mut canonical_groups: HashMap<String, (String, String, BTreeSet<String>)> = HashMap::new();
    let mut new_links_count = 0usize;

    for group in by_base_title.values() {
        if group.len() < 2 {
            continue;
        }
        for i in 0..group.len() {
            for j in (i + 1)..group.len() {
                let a = group[i];
                let b = group[j];
                if let Some(ev) = match_same_master(a, b) {
                    let existing_links = db.get_identity_links_for_key("recording", &a.id);
                    let already_linked = existing_links.iter().any(|l| {
                        (l.left_key == a.id && l.right_key == b.id)
                            || (l.left_key == b.id && l.right_key == a.id)
                    });
                    if !already_linked {
                        new_links_count += 1;
                    }
                    let entry = canonical_groups
                        .entry(ev.canonical_id.clone())
                        .or_insert_with(|| (a.title.clone(), a.artist.clone(), BTreeSet::new()));
                    entry.2.insert(a.id.clone());
                    entry.2.insert(b.id.clone());
                    exact_matches.push(MigrationExactMatch {
                        left_track_id: a.id.clone(),
                        right_track_id: b.id.clone(),
                        canonical_id: ev.canonical_id,
                        confidence: ev.confidence,
                        reasons: ev.reasons,
                    });
                } else {
                    // Check if same artist key & same base title -> flag as ambiguous (version mismatch or missing/divergent duration)
                    let ca = track_contributor_keys(a);
                    let cb = track_contributor_keys(b);
                    let artist_overlap = !ca.is_empty() && ca.intersection(&cb).next().is_some();
                    if artist_overlap {
                        let va = classify_version(&a.title);
                        let vb = classify_version(&b.title);
                        let reason = if !versions_compatible(va, vb) {
                            format!(
                                "different_versions:{:?}_vs_{:?}",
                                va, vb
                            )
                        } else if a.duration_sec <= 0.0 || b.duration_sec <= 0.0 {
                            "missing_duration".to_string()
                        } else {
                            format!(
                                "duration_mismatch:{:.1}s_vs_{:.1}s",
                                a.duration_sec, b.duration_sec
                            )
                        };
                        ambiguous_cases.push(MigrationAmbiguousCase {
                            entity_type: "track".into(),
                            left_id: a.id.clone(),
                            right_id: b.id.clone(),
                            label: format!("{} — {}", a.artist, a.title),
                            reason,
                        });
                    }
                }
            }
        }
    }

    // Check followed artists with identical normalized names across distinct IDs (namesakes -> ambiguous, never auto-merge!)
    let mut followed_by_key: HashMap<String, Vec<i64>> = HashMap::new();
    for a in &followed {
        let k = artist_key(&a.name);
        if !k.is_empty() {
            followed_by_key.entry(k).or_default().push(a.artist_id);
        }
    }
    for (k, ids) in followed_by_key {
        if ids.len() >= 2 {
            ambiguous_cases.push(MigrationAmbiguousCase {
                entity_type: "artist".into(),
                left_id: ids[0].to_string(),
                right_id: ids[1].to_string(),
                label: k,
                reason: "same_artist_name_without_direct_proof".into(),
            });
        }
    }

    let duplicates: Vec<MigrationDuplicateGroup> = canonical_groups
        .into_iter()
        .filter(|(_, (_, _, ids))| ids.len() >= 2)
        .map(|(canonical_id, (title, artist, ids))| MigrationDuplicateGroup {
            canonical_id,
            title,
            artist,
            track_ids: ids.into_iter().collect(),
        })
        .collect();

    MigrationDryRunReport {
        algo_version: IDENTITY_ALGO_VERSION.into(),
        total_tracks: tracks.len(),
        by_source,
        followed_artists_count: followed.len(),
        saved_albums_count: saved_albums.len(),
        playlists_count: playlists.len(),
        new_identities_count,
        existing_identities_count,
        new_links_count,
        exact_matches,
        ambiguous_cases,
        duplicates,
    }
}

/// Apply lossless, backed-up, reversible, idempotent identity migration.
/// Creates a SQLite backup (`VACUUM INTO`) before writing any identity records or links.
/// Never deletes or alters existing user track IDs, favorites, playlists, subscriptions, dislikes, or history.
pub fn apply_library_migration(db: &MusicDb) -> Result<MigrationApplyResult> {
    let report = dry_run_library_migration(db);
    if report.new_identities_count == 0 && report.new_links_count == 0 {
        return Ok(MigrationApplyResult {
            run_id: String::new(),
            status: "noop".into(),
            idempotent_noop: true,
            backup_path: String::new(),
            identities_added: 0,
            links_added: 0,
            report,
        });
    }

    let run_id = format!("mig-{}", Uuid::new_v4());
    let backup_path = db
        .db_path
        .with_file_name(format!("music.before-{run_id}.db"));
    db.backup_database_to(&backup_path)?;

    let now = now_ms();
    let mut changes: Vec<RecordedChange> = Vec::new();
    let mut identities_added = 0usize;
    let mut links_added = 0usize;

    let tracks = db.get_all_tracks();
    for t in &tracks {
        let (svc, native) = native_id_from_track_id(&t.id);
        if db.get_entity_identity("track", &svc, &native).is_none() {
            db.upsert_entity_identity(&EntityIdentity {
                entity_type: "track".into(),
                service: svc.clone(),
                native_id: native.clone(),
                encoded_id: t.deezer_id,
                track_id: t.id.clone(),
                canonical_id: canonical_recording_id(t),
                display_name: format!("{} — {}", t.artist, t.title),
                source_url: t.source_url.clone(),
                extra_json: serde_json::json!({
                    "isrc": t.isrc,
                    "duration_sec": t.duration_sec,
                    "version": classify_version(&t.title).as_tag().unwrap_or("original"),
                })
                .to_string(),
                algo_version: IDENTITY_ALGO_VERSION.into(),
                updated_at: now,
            });
            changes.push(RecordedChange {
                kind: "identity".into(),
                entity_type: "track".into(),
                a: svc,
                b: native,
            });
            identities_added += 1;
        }
    }

    for m in &report.exact_matches {
        let existing_links = db.get_identity_links_for_key("recording", &m.left_track_id);
        let already = existing_links.iter().any(|l| {
            (l.left_key == m.left_track_id && l.right_key == m.right_track_id)
                || (l.left_key == m.right_track_id && l.right_key == m.left_track_id)
        });
        if !already {
            let (l, r) = if m.left_track_id <= m.right_track_id {
                (m.left_track_id.clone(), m.right_track_id.clone())
            } else {
                (m.right_track_id.clone(), m.left_track_id.clone())
            };
            db.save_identity_link(&IdentityLink {
                entity_type: "recording".into(),
                left_key: l.clone(),
                right_key: r.clone(),
                canonical_id: m.canonical_id.clone(),
                confidence: m.confidence,
                evidence_json: serde_json::to_string(&m.reasons).unwrap_or_else(|_| "[]".into()),
                algo_version: IDENTITY_ALGO_VERSION.into(),
                created_at: now,
            });
            changes.push(RecordedChange {
                kind: "link".into(),
                entity_type: "recording".into(),
                a: l,
                b: r,
            });
            links_added += 1;
        }
    }

    let backup_str = backup_path.to_string_lossy().to_string();
    db.save_migration_run(&MigrationRunRecord {
        run_id: run_id.clone(),
        algo_version: IDENTITY_ALGO_VERSION.into(),
        status: "applied".into(),
        backup_path: backup_str.clone(),
        report_json: serde_json::to_string(&report).unwrap_or_else(|_| "{}".into()),
        changes_json: serde_json::to_string(&changes).unwrap_or_else(|_| "[]".into()),
        created_at: now,
        updated_at: now,
    })?;

    Ok(MigrationApplyResult {
        run_id,
        status: "applied".into(),
        idempotent_noop: false,
        backup_path: backup_str,
        identities_added,
        links_added,
        report,
    })
}

/// Reverse a previously applied migration run, removing only the identity rows and links it created.
pub fn rollback_library_migration(db: &MusicDb, run_id: Option<&str>) -> Result<String> {
    let record = match run_id {
        Some(id) if !id.trim().is_empty() => db
            .get_migration_run(id.trim())
            .ok_or_else(|| anyhow!("Миграция {id} не найдена"))?,
        _ => db
            .get_latest_migration_run()
            .ok_or_else(|| anyhow!("Нет применённых миграций для отката"))?,
    };
    if record.status == "rolled_back" {
        return Ok(record.run_id);
    }
    let changes: Vec<RecordedChange> =
        serde_json::from_str(&record.changes_json).unwrap_or_default();
    for ch in changes {
        if ch.kind == "identity" {
            db.delete_entity_identity(&ch.entity_type, &ch.a, &ch.b);
        } else if ch.kind == "link" {
            db.delete_identity_link(&ch.entity_type, &ch.a, &ch.b);
        }
    }
    db.update_migration_run_status(&record.run_id, "rolled_back")?;
    Ok(record.run_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Contributor;
    use tempfile::tempdir;

    fn mk(id: &str, source: &str, artist: &str, title: &str, dur: f64, isrc: &str) -> Track {
        Track {
            id: id.into(),
            source: source.into(),
            title: title.into(),
            artist: artist.into(),
            contributors: vec![Contributor {
                id: 0,
                name: artist.into(),
            }],
            duration_sec: dur,
            isrc: isrc.into(),
            ..Default::default()
        }
    }

    #[test]
    fn version_classifier_separates_all_variants_ru_and_en() {
        assert_eq!(classify_version("Группа крови"), VersionKind::Original);
        assert_eq!(classify_version("Blinding Lights (Remastered 2024)"), VersionKind::Original);
        assert_eq!(classify_version("Группа крови (Live)"), VersionKind::Live);
        assert_eq!(classify_version("Группа крови — лайв на концерте"), VersionKind::Live);
        assert_eq!(classify_version("Starboy (Kygo Remix)"), VersionKind::Remix);
        assert_eq!(classify_version("Песня (Ремикс)"), VersionKind::Remix);
        assert_eq!(classify_version("Группа крови (кавер)"), VersionKind::Cover);
        assert_eq!(classify_version("Numb (Piano Cover)"), VersionKind::Cover);
        assert_eq!(classify_version("Track (Instrumental)"), VersionKind::Instrumental);
        assert_eq!(classify_version("Трек (Минусовка)"), VersionKind::Instrumental);
        assert_eq!(classify_version("Song (Slowed + Reverb)"), VersionKind::Slowed);
        assert_eq!(classify_version("Трек (замедленная)"), VersionKind::Slowed);
        assert_eq!(classify_version("Song (Sped Up)"), VersionKind::SpedUp);
        assert_eq!(classify_version("Трек (ускоренная)"), VersionKind::SpedUp);
        assert_eq!(classify_version("Song (Acoustic)"), VersionKind::Acoustic);
        assert_eq!(classify_version("Song (Demo)"), VersionKind::Demo);
    }

    #[test]
    fn same_master_collapses_into_one_row_while_versions_stay_separate() {
        let ym = mk("ym:101", "yandex", "Кино", "Группа крови", 285.0, "");
        let yt = mk("yt:abcdefghijk", "youtube", "Кино", "Группа крови", 286.0, "");
        let live = mk("yt:live1234567", "youtube", "Кино", "Группа крови (Live)", 290.0, "");
        let slowed = mk("sc:555", "soundcloud", "Кино", "Группа крови (slowed)", 320.0, "");
        let cover = mk("yt:cov12345678", "youtube", "Вася", "Группа крови (кавер)", 285.0, "");

        let collapsed = collapse_same_master_tracks(vec![ym, yt, live, slowed, cover]);
        assert_eq!(collapsed.len(), 4, "same master merges into one row; live, slowed, cover stay separate");
        assert_eq!(collapsed[0].id, "ym:101");
        assert_eq!(collapsed[0].alternate_sources.len(), 2);
        assert_eq!(collapsed[0].alternate_sources[0].source, "yandex");
        assert_eq!(collapsed[0].alternate_sources[1].source, "youtube");
    }

    #[test]
    fn unverified_upload_never_merges_with_official_recording() {
        let official = mk("ym:1", "yandex", "Artist", "Track", 200.0, "");
        let mut ugc = mk("yt:ugc12345678", "youtube", "Artist", "Track", 200.0, "");
        ugc.release_tier = Some("unverified".into());
        assert!(match_same_master(&official, &ugc).is_none());
        let collapsed = collapse_same_master_tracks(vec![official, ugc]);
        assert_eq!(collapsed.len(), 2);
    }

    #[test]
    fn artist_linking_never_merges_namesakes_without_proof() {
        let a = ArtistIdentityProfile {
            service: "yandex".into(),
            native_id: "100".into(),
            encoded_id: 10_000_000_000_100,
            name: "Phoenix".into(),
            external_urls: vec![],
            tracks: vec![mk("ym:1", "yandex", "Phoenix", "Lisztomania", 241.0, "FR9W10900123")],
            album_titles: vec!["Wolfgang Amadeus Phoenix".into()],
            ..Default::default()
        };
        let b_namesake = ArtistIdentityProfile {
            service: "soundcloud".into(),
            native_id: "200".into(),
            encoded_id: 30_000_000_000_200,
            name: "Phoenix".into(),
            external_urls: vec![],
            tracks: vec![mk("sc:2", "soundcloud", "Phoenix", "Midnight Beats", 180.0, "")],
            album_titles: vec!["Lo-Fi Tape".into()],
            ..Default::default()
        };
        assert!(
            evaluate_artist_link(&a, &b_namesake).is_none(),
            "namesake with no shared releases/ISRC/links must NOT be merged"
        );

        let b_confirmed_isrc = ArtistIdentityProfile {
            service: "soundcloud".into(),
            native_id: "300".into(),
            encoded_id: 30_000_000_000_300,
            name: "Phoenix".into(),
            external_urls: vec![],
            tracks: vec![mk("sc:3", "soundcloud", "Phoenix", "Lisztomania", 241.0, "FR9W10900123")],
            album_titles: vec![],
            ..Default::default()
        };
        let link = evaluate_artist_link(&a, &b_confirmed_isrc).expect("shared ISRC confirms identity");
        assert!(link.confidence >= 0.95);
        assert!(link.evidence_json.contains("shared_isrc:FR9W10900123"));

        let b_confirmed_discog = ArtistIdentityProfile {
            service: "ytmusic".into(),
            native_id: "UC123456".into(),
            encoded_id: 40_000_000_000_001,
            name: "Phoenix".into(),
            external_urls: vec![],
            tracks: vec![
                mk("yt:aaaaaaaaaaa", "youtube", "Phoenix", "Lisztomania", 242.0, ""),
                mk("yt:bbbbbbbbbbb", "youtube", "Phoenix", "1901", 193.0, ""),
            ],
            album_titles: vec!["Wolfgang Amadeus Phoenix".into()],
            ..Default::default()
        };
        let mut a2 = a.clone();
        a2.tracks.push(mk("ym:2", "yandex", "Phoenix", "1901", 194.0, ""));
        let link2 = evaluate_artist_link(&a2, &b_confirmed_discog).expect("shared discography confirms identity");
        assert!(link2.confidence >= 0.90);
    }

    #[test]
    fn lossless_migration_dry_run_backup_idempotent_and_reversible() {
        let dir = tempdir().unwrap();
        let db = MusicDb::open(dir.path(), "listener").unwrap();

        let dz = mk("dz:500", "deezer", "Скриптонит", "Положение", 279.0, "");
        let ym = mk("ym:900", "yandex", "Скриптонит", "Положение", 280.0, "");
        let live = mk("yt:live1234567", "youtube", "Скриптонит", "Положение (Live)", 300.0, "");
        db.upsert_track(&dz).unwrap();
        db.upsert_track(&ym).unwrap();
        db.upsert_track(&live).unwrap();
        db.set_favorite("dz:500", true);
        let pl = db
            .create_playlist(None, "Старый плейлист", "", "", &[], &["dz:500".into(), "yt:live1234567".into()])
            .unwrap();

        // 1) Dry run writes nothing
        let dry = dry_run_library_migration(&db);
        assert_eq!(dry.total_tracks, 3);
        assert_eq!(dry.exact_matches.len(), 1);
        assert_eq!(dry.ambiguous_cases.len(), 2); // live vs dz & live vs ym
        assert_eq!(dry.duplicates.len(), 1);
        assert!(db.list_entity_identities(None).is_empty(), "dry-run must not write");

        // 2) Apply creates backup, registers identities & exact link, preserves old IDs & playlist order
        let applied = apply_library_migration(&db).unwrap();
        assert!(!applied.idempotent_noop);
        assert!(std::path::Path::new(&applied.backup_path).exists(), "SQLite backup must exist");
        assert_eq!(applied.identities_added, 3);
        assert_eq!(applied.links_added, 1);
        assert_eq!(db.get_favorites().len(), 1);
        assert_eq!(db.get_favorites()[0].id, "dz:500");
        let pl_after = db.get_playlist(&pl.id).unwrap();
        assert_eq!(pl_after.tracks.len(), 2);
        assert_eq!(pl_after.tracks[0].id, "dz:500");
        assert_eq!(pl_after.tracks[1].id, "yt:live1234567");

        // 3) Re-run is strictly idempotent
        let rerun = apply_library_migration(&db).unwrap();
        assert!(rerun.idempotent_noop);
        assert_eq!(rerun.identities_added, 0);
        assert_eq!(rerun.links_added, 0);

        // 4) Rollback cleanly removes migration records without touching user library
        let rolled = rollback_library_migration(&db, Some(&applied.run_id)).unwrap();
        assert_eq!(rolled, applied.run_id);
        assert!(db.list_entity_identities(None).is_empty());
        assert_eq!(db.get_favorites().len(), 1);
        assert_eq!(db.get_playlist(&pl.id).unwrap().tracks.len(), 2);
    }

    #[test]
    fn collapse_promotes_yandex_over_ytm_and_upgrades_letterboxed_cover() {
        let mut yt = mk("yt:abc12345678", "youtube", "Артист", "Песня", 140.0, "");
        yt.cover_url = "https://i.ytimg.com/vi/abc12345678/hqdefault.jpg".into();
        let mut ym = mk("ym:999001", "yandex", "Артист", "Песня", 140.0, "");
        ym.cover_url = "https://avatars.yandex.net/get-music-content/1/abc/600x600".into();
        let sc = mk("sc:555001", "soundcloud", "Артист", "Песня +guest", 141.0, "");

        // Even when YTM arrives first, Yandex becomes primary and square cover wins.
        let collapsed = collapse_same_master_tracks(vec![yt, ym, sc]);
        assert_eq!(collapsed.len(), 1);
        assert_eq!(collapsed[0].id, "ym:999001");
        assert_eq!(collapsed[0].source, "yandex");
        assert_eq!(
            collapsed[0].cover_url,
            "https://avatars.yandex.net/get-music-content/1/abc/600x600"
        );
        assert_eq!(collapsed[0].alternate_sources.len(), 3);
        assert_eq!(collapsed[0].alternate_sources[0].source, "yandex");
    }

    #[test]
    fn soundcloud_collab_and_producer_suffixes_match_master_without_merging_versions() {
        assert!(titles_match_for_master("песня птиц", "песня птиц/kencurrie"));
        assert!(titles_match_for_master("ПАПА", "ПАПА +tewiq, фортуна⋆812"));
        assert!(!titles_match_for_master("песня птиц", "другая песня"));

        let ym = mk("ym:1", "yandex", "Артист", "песня птиц", 140.0, "");
        let sc_same = mk("sc:2", "soundcloud", "Артист", "песня птиц/kencurrie", 143.0, "");
        let sc_slowed = mk("sc:3", "soundcloud", "Артист", "песня птиц (slowed)", 165.0, "");
        let sc_demo = mk("sc:4", "soundcloud", "Артист", "песня птиц (demo)", 140.0, "");
        assert!(match_same_master(&ym, &sc_same).is_some());
        assert!(match_same_master(&ym, &sc_slowed).is_none());
        assert!(match_same_master(&ym, &sc_demo).is_none());
    }

    #[test]
    fn artist_linking_rejects_unverified_fan_reupload_accounts_and_accepts_direct_or_credible_profiles() {
        let ym = ArtistIdentityProfile {
            service: "yandex".into(),
            native_id: "23300354".into(),
            encoded_id: 10_000_023_300_354,
            name: "тёмный принц".into(),
            external_urls: vec!["https://music.yandex.ru/artist/23300354".into()],
            trusted_outgoing_urls: vec!["https://t.me/officialchannel".into()],
            tracks: vec![
                mk("ym:1", "yandex", "тёмный принц", "ты че обиделась", 90.0, ""),
                mk("ym:2", "yandex", "тёмный принц", "автозаправка", 94.0, ""),
            ],
            album_titles: vec!["MILITANTUM".into()],
            verified: true,
            followers: None,
            monthly_listeners: Some(4_000_000),
        };

        // Tiny fan account that copied the official Telegram link & reuploaded tracks -> MUST reject
        let fan_clone = ArtistIdentityProfile {
            service: "soundcloud".into(),
            native_id: "1679062181".into(),
            encoded_id: 30_001_679_062_181,
            name: "тёмный принц".into(),
            external_urls: vec![
                "https://soundcloud.com/fanclone".into(),
                "https://t.me/officialchannel".into(),
            ],
            tracks: vec![
                mk("sc:10", "soundcloud", "тёмный принц", "ты че обиделась", 90.0, ""),
                mk("sc:11", "soundcloud", "тёмный принц", "автозаправка", 94.0, ""),
            ],
            verified: false,
            followers: Some(187),
            ..Default::default()
        };
        assert!(
            evaluate_artist_link(&ym, &fan_clone).is_none(),
            "tiny unverified fan reupload account must be rejected even with copied social URL"
        );

        // Explicit "(Unreleased)" fan archive handle -> MUST reject
        let archive = ArtistIdentityProfile {
            service: "soundcloud".into(),
            native_id: "99999".into(),
            encoded_id: 30_000_000_099_999,
            name: "тёмный принц (Unreleased)".into(),
            external_urls: vec!["https://soundcloud.com/darkprince_unreleased".into()],
            tracks: fan_clone.tracks.clone(),
            verified: false,
            followers: Some(5_000),
            ..Default::default()
        };
        assert!(evaluate_artist_link(&ym, &archive).is_none());

        // Real artist SoundCloud account with credible following and overlapping discography -> MUST confirm
        let real_sc = ArtistIdentityProfile {
            service: "soundcloud".into(),
            native_id: "1358440575".into(),
            encoded_id: 30_001_358_440_575,
            name: "тёмный принц".into(),
            external_urls: vec!["https://soundcloud.com/darkprinceee".into()],
            tracks: fan_clone.tracks.clone(),
            verified: false,
            followers: Some(178_567),
            ..Default::default()
        };
        let confirmed = evaluate_artist_link(&ym, &real_sc).expect("real artist SC must confirm");
        assert!(confirmed.confidence >= 0.90);

        // YTM artist browse omits durations on Top Songs, but shares albums + titles -> MUST confirm
        let ytm_no_dur = ArtistIdentityProfile {
            service: "ytmusic".into(),
            native_id: "UC_GudPPmAWnBmu9cwOrAJXg".into(),
            encoded_id: 43_301_999_896_320,
            name: "тёмный принц".into(),
            tracks: vec![
                mk("yt:aaaaaaaaaaa", "youtube", "тёмный принц", "ты че обиделась", 0.0, ""),
                mk("yt:bbbbbbbbbbb", "youtube", "тёмный принц", "автозаправка", 0.0, ""),
            ],
            album_titles: vec!["MILITANTUM".into(), "ты че обиделась".into()],
            verified: true,
            ..Default::default()
        };
        let mut ym_with_two_albums = ym.clone();
        ym_with_two_albums.album_titles.push("ты че обиделась".into());
        let ytm_link = evaluate_artist_link(&ytm_no_dur, &ym_with_two_albums)
            .expect("YTM artist with matching albums+titles without durations must confirm");
        assert!(ytm_link.confidence >= 0.89);

        // Space-collapsed titles match ("в клубе" == "вклубе")
        assert!(titles_match_for_master("вклубе", "в клубе"));
        assert!(is_reupload_account_hint("Кино", "https://soundcloud.com/kino-119988254"));
    }
}
