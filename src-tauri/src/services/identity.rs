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

pub const IDENTITY_ALGO_VERSION: &str = "1.1.6-v1";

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
static ISRC_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Z]{2}[A-Z0-9]{3}\d{7}$").unwrap());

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
    let norm = normalize_text(&no_feat);
    if norm.is_empty() {
        normalize_text(title)
    } else {
        norm
    }
}

pub fn split_artist_names(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let replaced = raw
        .replace(" feat. ", ", ")
        .replace(" ft. ", ", ")
        .replace(" featuring ", ", ")
        .replace(" при уч. ", ", ")
        .replace(" & ", ", ")
        .replace(" x ", ", ")
        .replace(" X ", ", ")
        .replace(" × ", ", ");
    for part in replaced.split([',', ';', '/']) {
        let k = artist_key(part.trim());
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
    let base_a = normalized_base_title(&a.title);
    let base_b = normalized_base_title(&b.title);
    if base_a.is_empty() || base_a != base_b {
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

fn source_priority(t: &Track) -> i32 {
    let playable_bonus = if t.playable.unwrap_or(true) { 20 } else { 0 };
    let tier_bonus = match t.release_tier.as_deref() {
        Some("unverified") => -30,
        Some("rare") => 0,
        _ => 10,
    };
    let provider_bonus = match t.source.as_str() {
        "yandex" => 8,
        "youtube" | "ytmusic" => 7,
        "itunes" => 6,
        "soundcloud" => 5,
        "deezer" => 4,
        _ => 1,
    };
    playable_bonus + tier_bonus + provider_bonus
}

/// Collapse identical master recordings across catalog providers into one row
/// carrying `alternate_sources` for user source choice, while keeping different
/// versions (live, remix, cover, slowed, sped up, instrumental, acoustic, demo)
/// and unverified uploads completely separate.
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
            // Ensure primary itself is present as first alternate source before appending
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
            // Enrich missing metadata on primary from the matched source
            if primary.isrc.is_empty() && !cand.isrc.is_empty() {
                primary.isrc = cand.isrc.clone();
                if let Some(isrc) = normalize_isrc(&primary.isrc) {
                    primary.canonical_id = Some(format!("isrc:{isrc}"));
                }
            }
            if primary.cover_url.is_empty() && !cand.cover_url.is_empty() {
                primary.cover_url = cand.cover_url.clone();
            }
            if primary.album.is_empty() && !cand.album.is_empty() {
                primary.album = cand.album.clone();
                if primary.album_id == 0 {
                    primary.album_id = cand.album_id;
                }
            }
            if primary.contributors.len() < cand.contributors.len() {
                primary.contributors = cand.contributors.clone();
            }
            // If primary was unplayable (or lower priority and identical score context) while cand is playable,
            // promote playable source info into primary while keeping all alternates
            if !primary.playable.unwrap_or(true) && cand.playable.unwrap_or(true)
                && source_priority(&cand) > source_priority(primary)
            {
                let alts = std::mem::take(&mut primary.alternate_sources);
                let canon = primary.canonical_id.clone();
                let isrc = if cand.isrc.is_empty() {
                    primary.isrc.clone()
                } else {
                    cand.isrc.clone()
                };
                *primary = cand;
                primary.isrc = isrc;
                primary.canonical_id = canon;
                primary.alternate_sources = alts;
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
    pub tracks: Vec<Track>,
    pub album_titles: Vec<String>,
}

/// Evaluate cross-service artist identity link strictly by proof.
/// NEVER merges artists by name or substring alone — requires direct links,
/// shared ISRCs, or overlapping verified recordings/discography.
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

    // 1) Direct cross-service URL reference (e.g., SoundCloud web-profile links to Yandex/YTM or shared canonical social URL)
    let norm_url = |u: &str| -> String {
        u.trim()
            .trim_end_matches('/')
            .to_ascii_lowercase()
            .replace("http://", "https://")
            .replace("://www.", "://")
    };
    let left_urls: HashSet<String> = left.external_urls.iter().map(|u| norm_url(u)).collect();
    let right_urls: HashSet<String> = right.external_urls.iter().map(|u| norm_url(u)).collect();
    for u in &left_urls {
        if !u.is_empty() && right_urls.contains(u) {
            evidence.push(format!("shared_external_url:{u}"));
            confidence = confidence.max(0.98);
        }
    }
    for u in &left_urls {
        if (!right.native_id.is_empty() && u.contains(&right.native_id.to_ascii_lowercase()))
            && (u.contains("soundcloud.com")
                || u.contains("music.yandex.")
                || u.contains("youtube.com")
                || u.contains("music.apple.com"))
        {
            evidence.push(format!("direct_profile_ref:{u}"));
            confidence = confidence.max(0.98);
        }
    }
    for u in &right_urls {
        if (!left.native_id.is_empty() && u.contains(&left.native_id.to_ascii_lowercase()))
            && (u.contains("soundcloud.com")
                || u.contains("music.yandex.")
                || u.contains("youtube.com")
                || u.contains("music.apple.com"))
        {
            evidence.push(format!("direct_profile_ref:{u}"));
            confidence = confidence.max(0.98);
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

    // 3) Shared discography: exact normalized artist key PLUS >=2 overlapping verified tracks
    //    (same base title + compatible version + duration <= 4s) OR >=1 shared album + >=1 shared track.
    let key_l = artist_key(&left.name);
    let key_r = artist_key(&right.name);
    let name_exact = !key_l.is_empty() && key_l == key_r;
    if name_exact {
        let mut matched_titles = HashSet::new();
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
                let br = normalized_base_title(&tr.title);
                if br != bl || !versions_compatible(vl, classify_version(&tr.title)) {
                    continue;
                }
                let dur_ok = tl.duration_sec > 0.0
                    && tr.duration_sec > 0.0
                    && (tl.duration_sec - tr.duration_sec).abs() <= 4.0;
                if dur_ok {
                    matched_titles.insert(bl.clone());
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

        if matched_titles.len() >= 2 {
            evidence.push(format!("shared_tracks:{}", matched_titles.len()));
            confidence = confidence.max(0.91);
        } else if !shared_albums.is_empty() && !matched_titles.is_empty() {
            evidence.push(format!(
                "shared_album_and_track:{}+{}",
                shared_albums.len(),
                matched_titles.len()
            ));
            confidence = confidence.max(0.87);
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
        };
        let b_namesake = ArtistIdentityProfile {
            service: "soundcloud".into(),
            native_id: "200".into(),
            encoded_id: 30_000_000_000_200,
            name: "Phoenix".into(),
            external_urls: vec![],
            tracks: vec![mk("sc:2", "soundcloud", "Phoenix", "Midnight Beats", 180.0, "")],
            album_titles: vec!["Lo-Fi Tape".into()],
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
}
