use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Contributor {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct AlternateSource {
    pub id: String,
    pub source: String,
    #[serde(default)]
    pub source_label: String,
    #[serde(default)]
    pub source_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub video_id: String,
    #[serde(default)]
    pub duration_sec: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uploader: String,
    #[serde(default = "default_true")]
    pub playable: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub isrc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Track {
    pub id: String,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default)]
    pub deezer_id: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub artist_id: i64,
    #[serde(default)]
    pub contributors: Vec<Contributor>,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub album_id: i64,
    #[serde(default)]
    pub duration_sec: f64,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub isrc: String,
    #[serde(default)]
    pub is_explicit: bool,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub is_favorite: bool,
    #[serde(default)]
    pub cached: bool,
    #[serde(default)]
    pub pinned_cache: bool,
    #[serde(default)]
    pub added_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playlist_added_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc_number: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_position: Option<i64>,
    #[serde(default)]
    pub last_played_at: Option<i64>,
    #[serde(default)]
    pub play_count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uploader: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playable: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternate_sources: Vec<AlternateSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EntityIdentity {
    pub entity_type: String,
    pub service: String,
    pub native_id: String,
    #[serde(default)]
    pub encoded_id: i64,
    #[serde(default)]
    pub track_id: String,
    #[serde(default)]
    pub canonical_id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub extra_json: String,
    #[serde(default)]
    pub algo_version: String,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct IdentityLink {
    pub entity_type: String,
    pub left_key: String,
    pub right_key: String,
    pub canonical_id: String,
    pub confidence: f64,
    pub evidence_json: String,
    pub algo_version: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationRunRecord {
    pub run_id: String,
    pub algo_version: String,
    pub status: String,
    pub backup_path: String,
    pub report_json: String,
    pub changes_json: String,
    pub created_at: i64,
    pub updated_at: i64,
}

fn default_source() -> String {
    "local".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    #[serde(flatten)]
    pub track: Track,
    pub history_id: i64,
    pub played_at: i64,
    pub duration_played_sec: f64,
    pub track_duration_sec: f64,
    pub completion_ratio: f64,
    pub outcome: String,
    #[serde(default)]
    pub context: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playlist {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub cover_url: String,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FollowedArtist {
    pub artist_id: i64,
    pub name: String,
    #[serde(default)]
    pub picture_url: String,
    pub followed_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedAlbum {
    pub album_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub artist_id: i64,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub release_date: String,
    pub saved_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DislikedItem {
    pub item_key: String,
    pub kind: String,
    #[serde(default)]
    pub track_id: String,
    #[serde(default)]
    pub artist_id: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHistoryEntry {
    pub query: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceMapping {
    pub track_id: String,
    pub provider: String,
    #[serde(default)]
    pub video_id: String,
    #[serde(default)]
    pub page_url: String,
    #[serde(default)]
    pub stream_url: String,
    #[serde(default)]
    pub content_type: String,
    #[serde(default)]
    pub byte_len: i64,
    #[serde(default)]
    pub duration_sec: f64,
    #[serde(default)]
    pub score: i64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub expires_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioCacheEntry {
    pub track_id: String,
    pub file_name: String,
    pub content_type: String,
    pub byte_len: i64,
    pub duration_sec: f64,
    pub last_accessed_at: i64,
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricsEntry {
    pub track_id: String,
    pub synced_lrc: Option<String>,
    pub plain_lyrics: Option<String>,
    pub instrumental: bool,
    pub status: String,
    pub offset_ms: i64,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tombstone {
    pub entity_key: String,
    pub collection: String,
    pub doc_id: String,
    pub deleted_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_true")]
    pub metadata: bool,
    #[serde(default = "default_true")]
    pub cover: bool,
    #[serde(default)]
    pub folder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
}

fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            metadata: true,
            cover: true,
            folder: String::new(),
            proxy: None,
        }
    }
}

pub type Preferences = HashMap<String, String>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrimRange {
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogMeta {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default, rename = "coverUrl")]
    pub cover_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Job {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub format: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub progress: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(default)]
    pub created: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "pendingCover")]
    pub pending_cover: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "coverWarning")]
    pub cover_warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "deletedAt")]
    pub deleted_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exported: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "exportError")]
    pub export_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "sourceId")]
    pub source_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "descriptionWarning")]
    pub description_warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "descriptionAnalysis")]
    pub description_analysis: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "manualAnalysis")]
    pub manual_analysis: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "analysisStatus")]
    pub analysis_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "analysisError")]
    pub analysis_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "libraryMode")]
    pub library_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "parentId")]
    pub parent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trim: Option<TrimRange>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "fadeIn")]
    pub fade_in: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "fadeOut")]
    pub fade_out: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "catalogMeta")]
    pub catalog_meta: Option<CatalogMeta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<Settings>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SeedArtist {
    pub id: i64,
    pub name: String,
    pub weight: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TasteArtist {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub picture_url: String,
    #[serde(default)]
    pub position: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GraphNeighbor {
    pub artist_id: i64,
    pub name: String,
    #[serde(default)]
    pub picture_url: String,
    #[serde(default)]
    pub weight: f64,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GeniusCacheEntry {
    pub track_id: String,
    pub song_id: i64,
    pub title: String,
    pub artist: String,
    pub url: String,
    pub about: String,
    pub lyrics_html: String,
    pub lines_json: String,
    pub annotations_json: String,
    pub status: String,
    pub source: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TrackFeatures {
    pub track_id: String,
    pub bpm: f64,
    pub gain: f64,
    pub release_year: i64,
    pub rank: i64,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserProfile {
    pub seed_artists: Vec<SeedArtist>,
    pub seed_album_ids: Vec<i64>,
    pub liked_track_ids: Vec<String>,
    pub recent_track_ids: Vec<String>,
    pub disliked_track_ids: Vec<String>,
    pub disliked_artist_ids: Vec<i64>,
    #[serde(default)]
    pub taste_artist_ids: Vec<i64>,
    #[serde(default)]
    pub wave_recent_track_ids: Vec<String>,
    #[serde(default)]
    pub wave_recent_artist_counts: HashMap<i64, i64>,
    #[serde(default)]
    pub all_heard_track_ids: Vec<String>,
    #[serde(default)]
    pub forgotten_favorites: Vec<Track>,
    #[serde(default)]
    pub recent_searches: Vec<String>,
}
