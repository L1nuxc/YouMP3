pub mod backup;

use crate::models::{
    AudioCacheEntry, Contributor, DislikedItem, EntityIdentity, FollowedArtist, GeniusCacheEntry,
    GraphNeighbor, HistoryEntry, IdentityLink, LyricsEntry, MigrationRunRecord, Playlist,
    SavedAlbum, SearchHistoryEntry, SourceMapping, TasteArtist, Tombstone, Track, TrackFeatures,
};
use crate::utils::now_ms;
use anyhow::{anyhow, Result};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use uuid::Uuid;

static PLAYLIST_ID_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[a-zA-Z0-9_-]{1,120}$").unwrap());

fn parse_contributors(json: Option<String>) -> Vec<Contributor> {
    let Some(s) = json else {
        return vec![];
    };
    serde_json::from_str::<Vec<Contributor>>(&s).unwrap_or_default()
}

fn source_label_for(source: &str) -> Option<String> {
    let label = match source {
        "yandex" => "Яндекс Музыка",
        "youtube" | "ytmusic" => "YouTube Music",
        "itunes" => "Apple Music",
        "soundcloud" => "SoundCloud",
        "deezer" => "Deezer",
        "local" => "Локальный файл",
        _ => return None,
    };
    Some(label.to_string())
}

fn hydrate_track(row: &Row<'_>) -> rusqlite::Result<Track> {
    let contributors_json: Option<String> = row.get("contributors_json").ok();
    let is_cached: i64 = row.get("is_cached").unwrap_or(0);
    let is_pinned_cache: i64 = row.get("is_pinned_cache").unwrap_or(0);
    let playlist_added_at: Option<i64> = row.get("playlist_added_at").ok().flatten();
    let disc_number: Option<i64> = row.get("disc_number").ok().flatten();
    let track_position: Option<i64> = row.get("track_position").ok().flatten();
    let source: String = row.get("source")?;
    let source_label = source_label_for(&source);
    Ok(Track {
        id: row.get("id")?,
        source,
        deezer_id: row.get::<_, Option<i64>>("deezer_id")?.unwrap_or(0),
        title: row.get("title")?,
        artist: row.get::<_, Option<String>>("artist")?.unwrap_or_default(),
        artist_id: row.get::<_, Option<i64>>("artist_id")?.unwrap_or(0),
        contributors: parse_contributors(contributors_json),
        album: row.get::<_, Option<String>>("album")?.unwrap_or_default(),
        album_id: row.get::<_, Option<i64>>("album_id")?.unwrap_or(0),
        duration_sec: row.get::<_, Option<f64>>("duration_sec")?.unwrap_or(0.0),
        cover_url: row.get::<_, Option<String>>("cover_url")?.unwrap_or_default(),
        isrc: row.get::<_, Option<String>>("isrc")?.unwrap_or_default(),
        is_explicit: row.get::<_, Option<i64>>("is_explicit")?.unwrap_or(0) != 0,
        source_url: row.get::<_, Option<String>>("source_url")?.unwrap_or_default(),
        job_id: row.get("job_id")?,
        is_favorite: row.get::<_, Option<i64>>("is_favorite")?.unwrap_or(0) != 0,
        cached: is_cached != 0,
        pinned_cache: is_pinned_cache != 0,
        added_at: row.get::<_, Option<i64>>("added_at")?.unwrap_or(0),
        playlist_added_at,
        disc_number,
        track_position,
        last_played_at: row.get("last_played_at")?,
        play_count: row.get::<_, Option<i64>>("play_count")?.unwrap_or(0),
        canonical_id: None,
        source_label,
        release_tier: None,
        uploader: None,
        version_tag: None,
        playable: None,
        alternate_sources: vec![],
    })
}

fn normalize_track_for_upsert(track: &Track) -> Result<(Track, String)> {
    let id = if !track.id.trim().is_empty() {
        track.id.trim().to_string()
    } else if track.deezer_id > 0 {
        format!("dz:{}", track.deezer_id)
    } else {
        return Err(anyhow!("Track id is required"));
    };
    let source = if !track.source.is_empty() {
        track.source.clone()
    } else if id.starts_with("dz:") {
        "deezer".to_string()
    } else if id.starts_with("ym:") {
        "yandex".to_string()
    } else if id.starts_with("it:") {
        "itunes".to_string()
    } else if id.starts_with("yt:") {
        "youtube".to_string()
    } else if id.starts_with("sc:") {
        "soundcloud".to_string()
    } else {
        "local".to_string()
    };
    let deezer_id = if track.deezer_id > 0 {
        track.deezer_id
    } else if let Some(rest) = id.strip_prefix("dz:") {
        rest.parse::<i64>().unwrap_or(0)
    } else {
        0
    };
    let contributors: Vec<Contributor> = track
        .contributors
        .iter()
        .filter_map(|c| {
            let name = c.name.trim().to_string();
            if name.is_empty() {
                None
            } else {
                Some(Contributor { id: c.id, name })
            }
        })
        .collect();
    let contributors_json = serde_json::to_string(&contributors).unwrap_or_else(|_| "[]".into());
    let added_at = if track.added_at > 0 {
        track.added_at
    } else {
        now_ms()
    };
    let mut norm = track.clone();
    norm.id = id;
    norm.source = source;
    norm.deezer_id = deezer_id;
    norm.contributors = contributors;
    norm.added_at = added_at;
    Ok((norm, contributors_json))
}

fn upsert_track_conn(conn: &Connection, track: &Track) -> Result<String> {
    let (n, contributors_json) = normalize_track_for_upsert(track)?;
    conn.execute(
        r#"
        INSERT INTO tracks (
            id, source, deezer_id, title, artist, artist_id, contributors_json,
            album, album_id, duration_sec, cover_url, isrc, is_explicit,
            source_url, job_id, is_favorite, added_at
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7,
            ?8, ?9, ?10, ?11, ?12, ?13,
            ?14, ?15, ?16, ?17
        )
        ON CONFLICT(id) DO UPDATE SET
            source = excluded.source,
            deezer_id = CASE WHEN excluded.deezer_id > 0 THEN excluded.deezer_id ELSE tracks.deezer_id END,
            title = CASE WHEN excluded.title != '' THEN excluded.title ELSE tracks.title END,
            artist = CASE WHEN excluded.artist != '' THEN excluded.artist ELSE tracks.artist END,
            artist_id = CASE WHEN excluded.artist_id > 0 THEN excluded.artist_id ELSE tracks.artist_id END,
            contributors_json = CASE WHEN json_array_length(excluded.contributors_json) > 0 AND json_array_length(excluded.contributors_json) >= json_array_length(tracks.contributors_json) THEN excluded.contributors_json ELSE tracks.contributors_json END,
            album = CASE WHEN excluded.album != '' THEN excluded.album ELSE tracks.album END,
            album_id = CASE WHEN excluded.album_id > 0 THEN excluded.album_id ELSE tracks.album_id END,
            duration_sec = CASE WHEN excluded.duration_sec > 0 THEN excluded.duration_sec ELSE tracks.duration_sec END,
            cover_url = CASE WHEN excluded.cover_url != '' THEN excluded.cover_url ELSE tracks.cover_url END,
            isrc = CASE WHEN excluded.isrc != '' THEN excluded.isrc ELSE tracks.isrc END,
            is_explicit = MAX(tracks.is_explicit, excluded.is_explicit),
            source_url = CASE WHEN excluded.source_url != '' THEN excluded.source_url ELSE tracks.source_url END,
            job_id = COALESCE(excluded.job_id, tracks.job_id)
        "#,
        params![
            n.id,
            n.source,
            n.deezer_id,
            n.title,
            n.artist,
            n.artist_id,
            contributors_json,
            n.album,
            n.album_id,
            n.duration_sec,
            n.cover_url,
            n.isrc,
            i64::from(n.is_explicit),
            n.source_url,
            n.job_id,
            i64::from(n.is_favorite),
            n.added_at,
        ],
    )?;
    Ok(n.id)
}

#[derive(Debug, Clone, Default)]
pub struct PlayMeta {
    pub run_id: Option<String>,
    pub duration_played_sec: f64,
    pub track_duration_sec: f64,
    pub completion_ratio: Option<f64>,
    pub outcome: Option<String>,
    pub context: Option<String>,
    pub mood: Option<String>,
    pub session_id: Option<String>,
}

pub mod journal;
pub struct MusicDb {
    pub db_path: PathBuf,
    conn: Mutex<Connection>,
}

impl MusicDb {
    pub fn open(downloads_dir: &Path, mode: &str) -> Result<Self> {
        std::fs::create_dir_all(downloads_dir)?;
        let db_path = downloads_dir.join(if mode == "studio" {
            "music-studio.db"
        } else {
            "music.db"
        });
        let existing=db_path.exists();
        let conn = Connection::open(&db_path)?;
        if existing && !conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='cloud_state')",[],|row|row.get::<_,bool>(0))? {
            let backup=db_path.with_extension("before-1.1.5.db");
            if !backup.exists(){conn.execute("VACUUM INTO ?1",[backup.to_string_lossy().as_ref()])?;}
        }
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS tracks (
              id TEXT PRIMARY KEY,
              source TEXT NOT NULL,
              deezer_id INTEGER DEFAULT 0,
              title TEXT NOT NULL,
              artist TEXT NOT NULL DEFAULT '',
              artist_id INTEGER DEFAULT 0,
              contributors_json TEXT DEFAULT '[]',
              album TEXT DEFAULT '',
              album_id INTEGER DEFAULT 0,
              duration_sec REAL DEFAULT 0,
              cover_url TEXT DEFAULT '',
              isrc TEXT DEFAULT '',
              is_explicit INTEGER DEFAULT 0,
              source_url TEXT DEFAULT '',
              job_id TEXT,
              is_favorite INTEGER DEFAULT 0,
              added_at INTEGER NOT NULL,
              last_played_at INTEGER,
              play_count INTEGER DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS playlists (
              id TEXT PRIMARY KEY,
              title TEXT NOT NULL,
              description TEXT DEFAULT '',
              cover_url TEXT DEFAULT '',
              created_at INTEGER NOT NULL,
              updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS playlist_tracks (
              playlist_id TEXT NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
              track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
              position INTEGER NOT NULL,
              added_at INTEGER NOT NULL,
              PRIMARY KEY (playlist_id, track_id)
            );

            CREATE TABLE IF NOT EXISTS source_mappings (
              track_id TEXT PRIMARY KEY,
              provider TEXT NOT NULL,
              video_id TEXT DEFAULT '',
              page_url TEXT NOT NULL,
              stream_url TEXT DEFAULT '',
              content_type TEXT DEFAULT '',
              byte_len INTEGER DEFAULT 0,
              duration_sec REAL DEFAULT 0,
              score INTEGER DEFAULT 0,
              pinned INTEGER DEFAULT 0,
              expires_at INTEGER DEFAULT 0,
              updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS audio_cache (
              track_id TEXT PRIMARY KEY,
              file_name TEXT NOT NULL,
              content_type TEXT NOT NULL,
              byte_len INTEGER NOT NULL,
              duration_sec REAL DEFAULT 0,
              last_accessed_at INTEGER NOT NULL,
              pinned INTEGER DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS lyrics_cache (
              track_id TEXT PRIMARY KEY,
              synced_lrc TEXT,
              plain_lyrics TEXT,
              instrumental INTEGER DEFAULT 0,
              status TEXT NOT NULL,
              offset_ms INTEGER DEFAULT 0,
              source TEXT DEFAULT 'lrclib',
              updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS saved_tracks (
              track_id TEXT PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
              saved_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS play_history (
              id INTEGER PRIMARY KEY AUTOINCREMENT,
              track_id TEXT NOT NULL,
              played_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS search_history (
              query TEXT PRIMARY KEY,
              updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS followed_artists (
              artist_id INTEGER PRIMARY KEY,
              name TEXT NOT NULL,
              picture_url TEXT DEFAULT '',
              followed_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS saved_albums (
              album_id INTEGER PRIMARY KEY,
              title TEXT NOT NULL,
              artist TEXT NOT NULL DEFAULT '',
              artist_id INTEGER DEFAULT 0,
              cover_url TEXT DEFAULT '',
              release_date TEXT DEFAULT '',
              saved_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS album_tracks (
              album_id INTEGER NOT NULL REFERENCES saved_albums(album_id) ON DELETE CASCADE,
              track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
              disc_number INTEGER NOT NULL DEFAULT 1,
              track_position INTEGER NOT NULL DEFAULT 0,
              PRIMARY KEY (album_id, track_id)
            );

            CREATE TABLE IF NOT EXISTS disliked_items (
              item_key TEXT PRIMARY KEY,
              kind TEXT NOT NULL,
              track_id TEXT DEFAULT '',
              artist_id INTEGER DEFAULT 0,
              title TEXT DEFAULT '',
              artist TEXT DEFAULT '',
              created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sync_meta (
              key TEXT PRIMARY KEY,
              value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sync_tombstones (
              entity_key TEXT PRIMARY KEY,
              collection TEXT NOT NULL,
              doc_id TEXT NOT NULL,
              deleted_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS lyrics_offsets (
              track_id TEXT PRIMARY KEY,
              offset_ms INTEGER NOT NULL DEFAULT 0,
              updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS taste_artists (
              artist_id INTEGER PRIMARY KEY,
              name TEXT NOT NULL,
              picture_url TEXT DEFAULT '',
              position INTEGER NOT NULL DEFAULT 0,
              added_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS wave_history (
              id INTEGER PRIMARY KEY AUTOINCREMENT,
              track_id TEXT NOT NULL,
              artist_id INTEGER DEFAULT 0,
              mood TEXT DEFAULT 'mix',
              session_id TEXT DEFAULT '',
              played_at INTEGER NOT NULL,
              outcome TEXT DEFAULT 'queued'
            );

            CREATE TABLE IF NOT EXISTS artist_graph_cache (
              artist_id INTEGER NOT NULL,
              related_artist_id INTEGER NOT NULL,
              related_name TEXT DEFAULT '',
              related_picture TEXT DEFAULT '',
              source TEXT NOT NULL DEFAULT 'deezer',
              weight REAL NOT NULL DEFAULT 1.0,
              updated_at INTEGER NOT NULL,
              PRIMARY KEY (artist_id, related_artist_id, source)
            );

            CREATE TABLE IF NOT EXISTS track_features_cache (
              track_id TEXT PRIMARY KEY,
              bpm REAL DEFAULT 0,
              gain REAL DEFAULT 0,
              release_year INTEGER DEFAULT 0,
              rank INTEGER DEFAULT 0,
              tags_json TEXT DEFAULT '[]',
              updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS wave_radio_cache (
              seed_key TEXT PRIMARY KEY,
              source TEXT NOT NULL,
              tracks_json TEXT NOT NULL DEFAULT '[]',
              updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS genius_cache (
              track_id TEXT PRIMARY KEY,
              song_id INTEGER DEFAULT 0,
              title TEXT DEFAULT '',
              artist TEXT DEFAULT '',
              url TEXT DEFAULT '',
              about TEXT DEFAULT '',
              lyrics_html TEXT DEFAULT '',
              lines_json TEXT DEFAULT '[]',
              annotations_json TEXT DEFAULT '{}',
              status TEXT NOT NULL,
              source TEXT DEFAULT 'genius',
              updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS entity_identities (
              entity_type TEXT NOT NULL,
              service TEXT NOT NULL,
              native_id TEXT NOT NULL,
              encoded_id INTEGER DEFAULT 0,
              track_id TEXT DEFAULT '',
              canonical_id TEXT DEFAULT '',
              display_name TEXT DEFAULT '',
              source_url TEXT DEFAULT '',
              extra_json TEXT DEFAULT '{}',
              algo_version TEXT NOT NULL DEFAULT '1.1.6',
              updated_at INTEGER NOT NULL,
              PRIMARY KEY (entity_type, service, native_id)
            );

            CREATE TABLE IF NOT EXISTS identity_links (
              entity_type TEXT NOT NULL,
              left_key TEXT NOT NULL,
              right_key TEXT NOT NULL,
              canonical_id TEXT NOT NULL,
              confidence REAL NOT NULL,
              evidence_json TEXT NOT NULL,
              algo_version TEXT NOT NULL DEFAULT '1.1.6',
              created_at INTEGER NOT NULL,
              PRIMARY KEY (entity_type, left_key, right_key)
            );

            CREATE TABLE IF NOT EXISTS migration_runs (
              run_id TEXT PRIMARY KEY,
              algo_version TEXT NOT NULL,
              status TEXT NOT NULL,
              backup_path TEXT NOT NULL DEFAULT '',
              report_json TEXT NOT NULL DEFAULT '{}',
              changes_json TEXT NOT NULL DEFAULT '[]',
              created_at INTEGER NOT NULL,
              updated_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_tracks_fav ON tracks(is_favorite, added_at DESC);
            CREATE INDEX IF NOT EXISTS idx_play_history_at ON play_history(played_at DESC, id DESC);
            CREATE INDEX IF NOT EXISTS idx_playlist_tracks_pos ON playlist_tracks(playlist_id, position ASC);
            CREATE INDEX IF NOT EXISTS idx_audio_cache_lru ON audio_cache(pinned, last_accessed_at ASC);
            CREATE INDEX IF NOT EXISTS idx_album_tracks_order ON album_tracks(album_id, disc_number ASC, track_position ASC);
            CREATE INDEX IF NOT EXISTS idx_wave_history_track ON wave_history(track_id, played_at DESC);
            CREATE INDEX IF NOT EXISTS idx_wave_history_artist ON wave_history(artist_id, played_at DESC);
            CREATE INDEX IF NOT EXISTS idx_wave_history_at ON wave_history(played_at DESC);
            CREATE INDEX IF NOT EXISTS idx_artist_graph_src ON artist_graph_cache(artist_id, updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_entity_id_encoded ON entity_identities(entity_type, encoded_id) WHERE encoded_id > 0;
            CREATE INDEX IF NOT EXISTS idx_entity_id_track ON entity_identities(track_id) WHERE track_id != '';
            CREATE INDEX IF NOT EXISTS idx_entity_id_canonical ON entity_identities(entity_type, canonical_id) WHERE canonical_id != '';
            CREATE INDEX IF NOT EXISTS idx_identity_links_canon ON identity_links(entity_type, canonical_id);

            -- Keep artist subscriptions and favorite taste artists unified
            INSERT OR IGNORE INTO taste_artists (artist_id, name, picture_url, position, added_at)
              SELECT artist_id, name, picture_url, 0, followed_at FROM followed_artists;
            INSERT OR IGNORE INTO followed_artists (artist_id, name, picture_url, followed_at)
              SELECT artist_id, name, picture_url, added_at FROM taste_artists;
            "#,
        )?;

        // Idempotent soft migrations for play_history behavioral columns
        let mut hist_cols = HashSet::new();
        {
            let mut stmt = conn.prepare("PRAGMA table_info(play_history)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            for name in rows.flatten() {
                hist_cols.insert(name);
            }
        }
        if !hist_cols.contains("duration_played_sec") {
            conn.execute_batch(
                "ALTER TABLE play_history ADD COLUMN duration_played_sec REAL DEFAULT 0",
            )?;
        }
        if !hist_cols.contains("track_duration_sec") {
            conn.execute_batch(
                "ALTER TABLE play_history ADD COLUMN track_duration_sec REAL DEFAULT 0",
            )?;
        }
        if !hist_cols.contains("completion_ratio") {
            conn.execute_batch(
                "ALTER TABLE play_history ADD COLUMN completion_ratio REAL DEFAULT 0",
            )?;
        }
        if !hist_cols.contains("outcome") {
            conn.execute_batch(
                "ALTER TABLE play_history ADD COLUMN outcome TEXT DEFAULT 'started'",
            )?;
        }
        if !hist_cols.contains("context") {
            conn.execute_batch(
                "ALTER TABLE play_history ADD COLUMN context TEXT DEFAULT 'manual'",
            )?;
        }

        // journal::install assigns stable IDs to unkeyed legacy plays.
        for (table, column) in [("play_history", "run_id"), ("play_history", "session_id"),
            ("wave_history", "run_id")] {
            let present: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
                params![table, column], |row| row.get(0))?;
            if !present {
                conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} TEXT NOT NULL DEFAULT ''"))?;
            }
        }
        conn.execute_batch("
            CREATE UNIQUE INDEX IF NOT EXISTS idx_play_run ON play_history(run_id) WHERE run_id <> '';
            CREATE UNIQUE INDEX IF NOT EXISTS idx_wave_run ON wave_history(run_id) WHERE run_id <> '';
        ")?;

        journal::install(&conn)?;
        Ok(Self {
            db_path,
            conn: Mutex::new(conn),
        })
    }

    pub fn linked_job_ids(&self) -> HashSet<String> {
        let conn = self.conn.lock();
        let mut out = HashSet::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT job_id FROM tracks WHERE job_id IS NOT NULL AND source != 'local'",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                for id in rows.flatten() {
                    out.insert(id);
                }
            }
        }
        out
    }

    fn get_track_conn(conn: &Connection, id: &str) -> Option<Track> {
        conn.query_row(
            r#"
            SELECT t.*, CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached
            FROM tracks t
            LEFT JOIN audio_cache ac ON ac.track_id = t.id
            WHERE t.id = ?1
            "#,
            params![id],
            hydrate_track,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn get_track(&self, id: &str) -> Option<Track> {
        let conn = self.conn.lock();
        Self::get_track_conn(&conn, id)
    }

    pub fn upsert_track(&self, track: &Track) -> Result<Track> {
        let conn = self.conn.lock();
        let id = upsert_track_conn(&conn, track)?;
        Self::get_track_conn(&conn, &id).ok_or_else(|| anyhow!("Failed to hydrate track"))
    }

    pub fn upsert_tracks(&self, tracks: &[Track]) -> Result<Vec<Track>> {
        if tracks.is_empty() {
            return Ok(vec![]);
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut ids = Vec::with_capacity(tracks.len());
        for t in tracks {
            ids.push(upsert_track_conn(&tx, t)?);
        }
        tx.commit()?;
        Ok(ids
            .into_iter()
            .filter_map(|id| Self::get_track_conn(&conn, &id))
            .collect())
    }

    pub fn set_track_job_id(&self, track_id: &str, job_id: Option<&str>) -> Option<Track> {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "UPDATE tracks SET job_id = ?1 WHERE id = ?2",
            params![job_id, track_id],
        );
        Self::get_track_conn(&conn, track_id)
    }

    pub fn set_favorite(&self, track_id: &str, fav: bool) -> Option<Track> {
        self.set_favorite_at(track_id, fav, now_ms())
    }

    pub fn set_favorite_at(&self, track_id: &str, fav: bool, at: i64) -> Option<Track> {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "UPDATE tracks SET added_at=CASE WHEN ?1=1 AND is_favorite=0 THEN ?3 ELSE added_at END,
                is_favorite = ?1 WHERE id = ?2",
            params![i64::from(fav), track_id, at],
        );
        let key = format!("favorites:{track_id}");
        if fav {
            let _ = conn.execute(
                "DELETE FROM sync_tombstones WHERE entity_key = ?1",
                params![key],
            );
        } else {
            let _ = conn.execute(
                "INSERT INTO sync_tombstones (entity_key, collection, doc_id, deleted_at) VALUES (?1, 'favorites', ?2, ?3) ON CONFLICT(entity_key) DO UPDATE SET deleted_at = excluded.deleted_at",
                params![key, track_id, at],
            );
        }
        Self::get_track_conn(&conn, track_id)
    }

    pub fn get_favorites(&self) -> Vec<Track> {
        let conn = self.conn.lock();
        let mut stmt = match conn.prepare(
            r#"
            SELECT t.*, CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached
            FROM tracks t
            LEFT JOIN audio_cache ac ON ac.track_id = t.id
            WHERE t.is_favorite = 1
            ORDER BY t.added_at DESC, t.id
            "#,
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        stmt.query_map([], hydrate_track)
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn local_artist_tracks(&self, artist_id: i64) -> Vec<Track> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT t.*, ac.track_id IS NOT NULL AS is_cached FROM tracks t
             LEFT JOIN audio_cache ac ON ac.track_id=t.id
             WHERE t.artist_id=?1 AND (t.is_favorite=1 OR ac.track_id IS NOT NULL
               OR t.id IN (SELECT track_id FROM saved_tracks)
               OR t.id IN (SELECT track_id FROM playlist_tracks)
               OR t.album_id IN (SELECT album_id FROM saved_albums))
             ORDER BY t.is_favorite DESC, t.last_played_at DESC, t.id LIMIT 200"
        ) else { return Vec::new(); };
        stmt.query_map([artist_id], hydrate_track)
            .map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    pub fn get_saved_tracks(&self) -> Vec<Track> {
        let conn = self.conn.lock();
        let mut stmt = match conn.prepare(
            "SELECT t.*, CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached FROM saved_tracks s JOIN tracks t ON t.id=s.track_id LEFT JOIN audio_cache ac ON ac.track_id = t.id ORDER BY s.saved_at DESC",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        stmt.query_map([], hydrate_track)
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn set_saved_track(&self, track: &Track, saved: bool) -> Result<()> {
        let mut conn = self.conn.lock();
        if saved {
            let tx = conn.transaction()?;
            let id = upsert_track_conn(&tx, track)?;
            tx.execute(
                "INSERT OR IGNORE INTO saved_tracks(track_id,saved_at) VALUES (?1,?2)",
                params![id, now_ms()],
            )?;
            tx.commit()?;
        } else {
            conn.execute(
                "DELETE FROM saved_tracks WHERE track_id=?1",
                params![track.id],
            )?;
        }
        Ok(())
    }

    fn get_playlist_conn(conn: &Connection, id: &str) -> Option<Playlist> {
        let row = conn
            .query_row(
                "SELECT id, title, description, cover_url, created_at, updated_at FROM playlists WHERE id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                },
            )
            .optional()
            .ok()
            .flatten()?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT pt.playlist_id, pt.position, pt.added_at AS playlist_added_at, t.*,
                       CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached
                FROM playlist_tracks pt
                JOIN tracks t ON t.id = pt.track_id
                LEFT JOIN audio_cache ac ON ac.track_id = t.id
                WHERE pt.playlist_id = ?1
                ORDER BY pt.position ASC, pt.track_id ASC
                "#,
            )
            .ok()?;
        let tracks: Vec<Track> = stmt
            .query_map(params![row.0], hydrate_track)
            .ok()?
            .flatten()
            .collect();
        Some(Playlist {
            id: row.0,
            title: row.1,
            description: row.2,
            cover_url: row.3,
            created_at: row.4,
            updated_at: row.5,
            tracks,
        })
    }

    pub fn get_playlist(&self, id: &str) -> Option<Playlist> {
        let conn = self.conn.lock();
        Self::get_playlist_conn(&conn, id)
    }

    pub fn get_playlists(&self) -> Vec<Playlist> {
        let conn = self.conn.lock();
        let rows: Vec<(String, String, String, String, i64, i64)> = {
            let Ok(mut stmt) = conn.prepare(
                "SELECT id, title, description, cover_url, created_at, updated_at FROM playlists ORDER BY updated_at DESC, created_at DESC",
            ) else {
                return vec![];
            };
            stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
        };

        let mut by_playlist: HashMap<String, Vec<Track>> = HashMap::new();
        if let Ok(mut stmt) = conn.prepare(
            r#"
            SELECT pt.playlist_id, pt.position, pt.added_at AS playlist_added_at, t.*,
                   CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached
            FROM playlist_tracks pt
            JOIN tracks t ON t.id = pt.track_id
            LEFT JOIN audio_cache ac ON ac.track_id = t.id
            ORDER BY pt.playlist_id ASC, pt.position ASC, pt.track_id ASC
            "#,
        ) {
            if let Ok(mapped) = stmt.query_map([], |r| {
                let pid: String = r.get("playlist_id")?;
                let track = hydrate_track(r)?;
                Ok((pid, track))
            }) {
                for (pid, track) in mapped.flatten() {
                    by_playlist.entry(pid).or_default().push(track);
                }
            }
        }

        rows.into_iter()
            .map(|(id, title, description, cover_url, created_at, updated_at)| {
                let tracks = by_playlist.remove(&id).unwrap_or_default();
                Playlist {
                    id,
                    title,
                    description,
                    cover_url,
                    created_at,
                    updated_at,
                    tracks,
                }
            })
            .collect()
    }

    pub fn create_playlist(
        &self,
        requested_id: Option<&str>,
        title: &str,
        description: &str,
        cover_url: &str,
        tracks: &[Track],
        track_ids: &[String],
    ) -> Result<Playlist> {
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return Err(anyhow!("Playlist title is required"));
        }
        let id = match requested_id {
            Some(req) if PLAYLIST_ID_RE.is_match(req) => req.to_string(),
            _ => Uuid::new_v4().to_string(),
        };
        let now = now_ms();
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO playlists (id, title, description, cover_url, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, clean_title, description, cover_url, now, now],
        )?;
        tx.execute(
            "DELETE FROM sync_tombstones WHERE entity_key = ?1",
            params![format!("playlists:{id}")],
        )?;
        let mut ordered = Vec::new();
        let mut seen = HashSet::new();
        for t in tracks {
            if let Ok(tid) = upsert_track_conn(&tx, t) {
                if seen.insert(tid.clone()) {
                    ordered.push(tid);
                }
            }
        }
        for tid in track_ids {
            let s = tid.trim();
            if !s.is_empty() && seen.insert(s.to_string()) {
                ordered.push(s.to_string());
            }
        }
        for (idx, tid) in ordered.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position, added_at) VALUES (?1, ?2, ?3, ?4)",
                params![id, tid, idx as i64, now],
            )?;
        }
        tx.commit()?;
        Self::get_playlist_conn(&conn, &id).ok_or_else(|| anyhow!("Failed to load created playlist"))
    }

    /// An authoritative cloud snapshot replaces membership, including an empty
    /// list. Local edits made during the pull win over an older remote snapshot.
    pub fn apply_synced_playlist(&self, p: &Playlist) -> Result<()> {
        if !PLAYLIST_ID_RE.is_match(&p.id) || p.title.trim().is_empty() {
            return Err(anyhow!("Некорректный плейлист в облаке"));
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM playlists WHERE id=?1 AND updated_at>=?2
            UNION ALL SELECT 1 FROM sync_tombstones WHERE entity_key='playlists:' || ?1 AND deleted_at>=?2)",
            params![p.id, p.updated_at], |r| r.get::<_, bool>(0))? { return Ok(()); }
        tx.execute("INSERT INTO playlists(id,title,description,cover_url,created_at,updated_at)
            VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO UPDATE SET title=excluded.title,
            description=excluded.description, cover_url=excluded.cover_url, updated_at=excluded.updated_at",
            params![p.id,p.title,p.description,p.cover_url,p.created_at,p.updated_at])?;
        tx.execute("DELETE FROM playlist_tracks WHERE playlist_id=?1", params![p.id])?;
        let mut ids = HashSet::new();
        for track in &p.tracks {
            let id = upsert_track_conn(&tx, track)?;
            if !ids.insert(id.clone()) { continue; }
            tx.execute("INSERT INTO playlist_tracks(playlist_id,track_id,position,added_at)
                VALUES (?1,?2,?3,?4)", params![p.id, id, (ids.len()-1) as i64, p.updated_at])?;
        }
        tx.execute("DELETE FROM sync_tombstones WHERE entity_key='playlists:' || ?1", params![p.id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_playlist(
        &self,
        id: &str,
        title: Option<&str>,
        description: Option<&str>,
        cover_url: Option<&str>,
    ) -> Option<Playlist> {
        let conn = self.conn.lock();
        let existing = Self::get_playlist_conn(&conn, id)?;
        let next_title = match title {
            Some(t) if !t.trim().is_empty() => t.trim().to_string(),
            _ => existing.title,
        };
        let next_desc = description
            .map(|s| s.to_string())
            .unwrap_or(existing.description);
        let next_cover = cover_url
            .map(|s| s.to_string())
            .unwrap_or(existing.cover_url);
        let _ = conn.execute(
            "UPDATE playlists SET title = ?1, description = ?2, cover_url = ?3, updated_at = ?4 WHERE id = ?5",
            params![next_title, next_desc, next_cover, now_ms(), id],
        );
        Self::get_playlist_conn(&conn, id)
    }

    pub fn delete_playlist(&self, id: &str) -> bool {
        let conn = self.conn.lock();
        let changes = conn
            .execute("DELETE FROM playlists WHERE id = ?1", params![id])
            .unwrap_or(0);
        if changes > 0 {
            let _ = conn.execute(
                "INSERT INTO sync_tombstones (entity_key, collection, doc_id, deleted_at) VALUES (?1, 'playlists', ?2, ?3) ON CONFLICT(entity_key) DO UPDATE SET deleted_at = excluded.deleted_at",
                params![format!("playlists:{id}"), id, now_ms()],
            );
        }
        changes > 0
    }

    pub fn add_track_to_playlist(
        &self,
        playlist_id: &str,
        track: Option<&Track>,
        track_id_str: Option<&str>,
    ) -> Result<Option<Playlist>> {
        let mut conn = self.conn.lock();
        if Self::get_playlist_conn(&conn, playlist_id).is_none() {
            return Ok(None);
        }
        let now = now_ms();
        let tx = conn.transaction()?;
        let tid = if let Some(t) = track {
            upsert_track_conn(&tx, t)?
        } else if let Some(s) = track_id_str {
            s.to_string()
        } else {
            return Err(anyhow!("Track is required"));
        };
        let max_pos: i64 = tx.query_row(
            "SELECT COALESCE(MAX(position), -1) FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist_id],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![playlist_id, tid, max_pos + 1, now],
        )?;
        tx.execute(
            "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
            params![now, playlist_id],
        )?;
        tx.commit()?;
        Ok(Self::get_playlist_conn(&conn, playlist_id))
    }

    pub fn remove_track_from_playlist(&self, playlist_id: &str, track_id: &str) -> Option<Playlist> {
        let conn = self.conn.lock();
        Self::get_playlist_conn(&conn, playlist_id)?;
        let changes = conn
            .execute(
                "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
                params![playlist_id, track_id],
            )
            .unwrap_or(0);
        if changes > 0 {
            let _ = conn.execute(
                "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
                params![now_ms(), playlist_id],
            );
        }
        Self::get_playlist_conn(&conn, playlist_id)
    }

    pub fn move_playlist_track(
        &self,
        playlist_id: &str,
        track_id: &str,
        target_id: &str,
    ) -> Option<Playlist> {
        let mut conn = self.conn.lock();
        Self::get_playlist_conn(&conn, playlist_id)?;
        let mut ids: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT track_id FROM playlist_tracks WHERE playlist_id=?1 ORDER BY position,track_id")
                .ok()?;
            let res = stmt
                .query_map(params![playlist_id], |r| r.get(0))
                .ok()?
                .flatten()
                .collect();
            res
        };
        let from = ids.iter().position(|x| x == track_id)?;
        let to = ids.iter().position(|x| x == target_id)?;
        if from != to {
            let item = ids.remove(from);
            ids.insert(to, item);
            let tx = conn.transaction().ok()?;
            for (idx, tid) in ids.iter().enumerate() {
                let _ = tx.execute(
                    "UPDATE playlist_tracks SET position=?1 WHERE playlist_id=?2 AND track_id=?3",
                    params![idx as i64, playlist_id, tid],
                );
            }
            let _ = tx.execute(
                "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
                params![now_ms(), playlist_id],
            );
            tx.commit().ok()?;
        }
        Self::get_playlist_conn(&conn, playlist_id)
    }

    pub fn reorder_playlist_tracks(
        &self,
        playlist_id: &str,
        ordered_ids: &[String],
    ) -> Option<Playlist> {
        let mut conn = self.conn.lock();
        Self::get_playlist_conn(&conn, playlist_id)?;
        let current_ids: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT track_id FROM playlist_tracks WHERE playlist_id=?1 ORDER BY position,track_id")
                .ok()?;
            let res = stmt
                .query_map(params![playlist_id], |r| r.get(0))
                .ok()?
                .flatten()
                .collect();
            res
        };
        let current_set: HashSet<&str> = current_ids.iter().map(|s| s.as_str()).collect();
        let mut next_ids = Vec::with_capacity(current_ids.len());
        let mut seen = HashSet::new();
        for raw_id in ordered_ids {
            if current_set.contains(raw_id.as_str()) && seen.insert(raw_id.clone()) {
                next_ids.push(raw_id.clone());
            }
        }
        for id in &current_ids {
            if seen.insert(id.clone()) {
                next_ids.push(id.clone());
            }
        }
        let tx = conn.transaction().ok()?;
        for (idx, tid) in next_ids.iter().enumerate() {
            let _ = tx.execute(
                "UPDATE playlist_tracks SET position=?1 WHERE playlist_id=?2 AND track_id=?3",
                params![idx as i64, playlist_id, tid],
            );
        }
        let _ = tx.execute(
            "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
            params![now_ms(), playlist_id],
        );
        tx.commit().ok()?;
        Self::get_playlist_conn(&conn, playlist_id)
    }

    pub fn duplicate_playlist(&self, playlist_id: &str) -> Result<Option<Playlist>> {
        let Some(source) = self.get_playlist(playlist_id) else {
            return Ok(None);
        };
        let ids: Vec<String> = source.tracks.iter().map(|t| t.id.clone()).collect();
        let created = self.create_playlist(
            None,
            &format!("{} (копия)", source.title),
            &source.description,
            &source.cover_url,
            &[],
            &ids,
        )?;
        Ok(Some(created))
    }

    pub fn get_followed_artists(&self) -> Vec<FollowedArtist> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT artist_id, name, picture_url, followed_at FROM followed_artists ORDER BY followed_at DESC",
        ) else {
            return vec![];
        };
        stmt.query_map([], |r| {
            Ok(FollowedArtist {
                artist_id: r.get(0)?,
                name: r.get(1)?,
                picture_url: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                followed_at: r.get(3)?,
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn follow_artist(
        &self,
        artist_id: i64,
        name: &str,
        picture_url: &str,
        followed_at: Option<i64>,
    ) -> Result<FollowedArtist> {
        if artist_id <= 0 {
            return Err(anyhow!("artist_id is required"));
        }
        let clean_name = if name.trim().is_empty() {
            format!("Artist #{artist_id}")
        } else {
            name.trim().to_string()
        };
        let now = followed_at.filter(|&v| v > 0).unwrap_or_else(now_ms);
        let conn = self.conn.lock();
        conn.execute(
            r#"
            INSERT INTO followed_artists (artist_id, name, picture_url, followed_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(artist_id) DO UPDATE SET
              name = excluded.name,
              picture_url = CASE WHEN excluded.picture_url != '' THEN excluded.picture_url ELSE followed_artists.picture_url END
            "#,
            params![artist_id, clean_name, picture_url, now],
        )?;
        let _ = conn.execute(
            r#"
            INSERT INTO taste_artists (artist_id, name, picture_url, position, added_at)
            VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(position) + 1, 0) FROM taste_artists), ?4)
            ON CONFLICT(artist_id) DO UPDATE SET
              name = excluded.name,
              picture_url = CASE WHEN excluded.picture_url != '' THEN excluded.picture_url ELSE taste_artists.picture_url END
            "#,
            params![artist_id, clean_name, picture_url, now],
        );
        let _ = conn.execute(
            "DELETE FROM sync_tombstones WHERE entity_key = ?1",
            params![format!("followedArtists:{artist_id}")],
        );
        Ok(FollowedArtist {
            artist_id,
            name: clean_name,
            picture_url: picture_url.to_string(),
            followed_at: now,
        })
    }

    pub fn unfollow_artist(&self, artist_id: i64) -> bool {
        let conn = self.conn.lock();
        let changes = conn
            .execute(
                "DELETE FROM followed_artists WHERE artist_id = ?1",
                params![artist_id],
            )
            .unwrap_or(0);
        let _ = conn.execute(
            "DELETE FROM taste_artists WHERE artist_id = ?1",
            params![artist_id],
        );
        if changes > 0 {
            let _ = conn.execute(
                "INSERT INTO sync_tombstones (entity_key, collection, doc_id, deleted_at) VALUES (?1, 'followedArtists', ?2, ?3) ON CONFLICT(entity_key) DO UPDATE SET deleted_at = excluded.deleted_at",
                params![format!("followedArtists:{artist_id}"), artist_id.to_string(), now_ms()],
            );
        }
        changes > 0
    }

    pub fn get_saved_albums(&self) -> Vec<SavedAlbum> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT album_id, title, artist, artist_id, cover_url, release_date, saved_at FROM saved_albums ORDER BY saved_at DESC",
        ) else {
            return vec![];
        };
        stmt.query_map([], |r| {
            Ok(SavedAlbum {
                album_id: r.get(0)?,
                id: None,
                title: r.get(1)?,
                artist: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                artist_id: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                cover_url: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                release_date: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                saved_at: r.get(6)?,
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn get_saved_album(&self, album_id: i64) -> Option<SavedAlbum> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT album_id, title, artist, artist_id, cover_url, release_date, saved_at FROM saved_albums WHERE album_id = ?1",
            params![album_id],
            |r| {
                let aid: i64 = r.get(0)?;
                Ok(SavedAlbum {
                    album_id: aid,
                    id: Some(aid),
                    title: r.get(1)?,
                    artist: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    artist_id: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                    cover_url: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    release_date: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    saved_at: r.get(6)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn save_album(
        &self,
        album_id: i64,
        title: &str,
        artist: &str,
        artist_id: i64,
        cover_url: &str,
        release_date: &str,
        saved_at: Option<i64>,
    ) -> Result<SavedAlbum> {
        if album_id <= 0 {
            return Err(anyhow!("album_id is required"));
        }
        let clean_title = if title.trim().is_empty() {
            format!("Album #{album_id}")
        } else {
            title.trim().to_string()
        };
        let now = saved_at.filter(|&v| v > 0).unwrap_or_else(now_ms);
        let conn = self.conn.lock();
        conn.execute(
            r#"
            INSERT INTO saved_albums (album_id, title, artist, artist_id, cover_url, release_date, saved_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(album_id) DO UPDATE SET
              title = excluded.title,
              artist = CASE WHEN excluded.artist != '' THEN excluded.artist ELSE saved_albums.artist END,
              artist_id = CASE WHEN excluded.artist_id > 0 THEN excluded.artist_id ELSE saved_albums.artist_id END,
              cover_url = CASE WHEN excluded.cover_url != '' THEN excluded.cover_url ELSE saved_albums.cover_url END,
              release_date = CASE WHEN excluded.release_date != '' THEN excluded.release_date ELSE saved_albums.release_date END
            "#,
            params![album_id, clean_title, artist, artist_id, cover_url, release_date, now],
        )?;
        let _ = conn.execute(
            "DELETE FROM sync_tombstones WHERE entity_key = ?1",
            params![format!("savedAlbums:{album_id}")],
        );
        Ok(SavedAlbum {
            album_id,
            id: None,
            title: clean_title,
            artist: artist.to_string(),
            artist_id,
            cover_url: cover_url.to_string(),
            release_date: release_date.to_string(),
            saved_at: now,
        })
    }

    pub fn set_album_tracks(&self, album_id: i64, tracks: &[Track]) -> Vec<Track> {
        if album_id <= 0 {
            return vec![];
        }
        let saved = match self.get_saved_album(album_id) {
            Some(a) => a,
            None => return vec![],
        };
        {
            let mut conn = self.conn.lock();
            if let Ok(tx) = conn.transaction() {
                let _ = tx.execute(
                    "DELETE FROM album_tracks WHERE album_id = ?1",
                    params![album_id],
                );
                for (idx, t) in tracks.iter().enumerate() {
                    if t.id.is_empty() && t.deezer_id <= 0 {
                        continue;
                    }
                    let mut copy = t.clone();
                    if copy.album_id <= 0 {
                        copy.album_id = album_id;
                    }
                    if copy.album.is_empty() {
                        copy.album = saved.title.clone();
                    }
                    if copy.cover_url.is_empty() {
                        copy.cover_url = saved.cover_url.clone();
                    }
                    if let Ok(tid) = upsert_track_conn(&tx, &copy) {
                        let disc = copy.disc_number.unwrap_or(1).max(1);
                        let pos = copy
                            .track_position
                            .filter(|&p| p > 0)
                            .unwrap_or((idx + 1) as i64);
                        let _ = tx.execute(
                            r#"
                            INSERT INTO album_tracks (album_id, track_id, disc_number, track_position)
                            VALUES (?1, ?2, ?3, ?4)
                            ON CONFLICT(album_id, track_id) DO UPDATE SET
                              disc_number = excluded.disc_number,
                              track_position = excluded.track_position
                            "#,
                            params![album_id, tid, disc, pos],
                        );
                    }
                }
                let _ = tx.commit();
            };
        }
        self.get_album_tracks(album_id)
    }

    pub fn get_album_tracks(&self, album_id: i64) -> Vec<Track> {
        let conn = self.conn.lock();
        let ordered: Vec<Track> = conn
            .prepare(
                r#"
                SELECT at.disc_number, at.track_position, t.*,
                       CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached,
                       CASE WHEN ac.pinned = 1 THEN 1 ELSE 0 END AS is_pinned_cache
                FROM album_tracks at
                JOIN tracks t ON t.id = at.track_id
                LEFT JOIN audio_cache ac ON ac.track_id = t.id
                WHERE at.album_id = ?1
                ORDER BY at.disc_number ASC, at.track_position ASC
                "#,
            )
            .and_then(|mut s| {
                Ok(s.query_map(params![album_id], hydrate_track)?
                    .flatten()
                    .collect())
            })
            .unwrap_or_default();
        if !ordered.is_empty() {
            return ordered;
        }
        conn.prepare(
            r#"
            SELECT t.*,
                   CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached,
                   CASE WHEN ac.pinned = 1 THEN 1 ELSE 0 END AS is_pinned_cache
            FROM tracks t
            LEFT JOIN audio_cache ac ON ac.track_id = t.id
            WHERE t.album_id = ?1
            ORDER BY t.added_at ASC, t.rowid ASC
            "#,
        )
        .and_then(|mut s| {
            Ok(s.query_map(params![album_id], hydrate_track)?
                .flatten()
                .collect())
        })
        .unwrap_or_default()
    }

    pub fn unsave_album(&self, album_id: i64) -> bool {
        let conn = self.conn.lock();
        let changes = conn
            .execute(
                "DELETE FROM saved_albums WHERE album_id = ?1",
                params![album_id],
            )
            .unwrap_or(0);
        if changes > 0 {
            let _ = conn.execute(
                "INSERT INTO sync_tombstones (entity_key, collection, doc_id, deleted_at) VALUES (?1, 'savedAlbums', ?2, ?3) ON CONFLICT(entity_key) DO UPDATE SET deleted_at = excluded.deleted_at",
                params![format!("savedAlbums:{album_id}"), album_id.to_string(), now_ms()],
            );
        }
        changes > 0
    }

    fn sanitize_play_meta(meta: &PlayMeta, fallback_dur: f64) -> (f64, f64, f64, String) {
        let dur_played = meta.duration_played_sec.max(0.0);
        let track_dur = if meta.track_duration_sec > 0.0 {
            meta.track_duration_sec
        } else {
            fallback_dur.max(0.0)
        };
        let ratio = match meta.completion_ratio {
            Some(r) if r.is_finite() => r.clamp(0.0, 1.0),
            _ if track_dur > 0.0 => (dur_played / track_dur).clamp(0.0, 1.0),
            _ => 0.0,
        };
        let outcome = match meta.outcome.as_deref() {
            Some(o @ ("started" | "early_skip" | "mid_skip" | "played" | "completed")) => {
                o.to_string()
            }
            _ => "started".to_string(),
        };
        (dur_played, track_dur, ratio, outcome)
    }

    pub fn record_play(
        &self,
        track: Option<&Track>,
        track_id: Option<&str>,
        meta: &PlayMeta,
    ) -> Result<Option<Track>> {
        let now = now_ms();
        let fallback_dur = track.map(|t| t.duration_sec).unwrap_or(0.0);
        let (dur_played, track_dur, ratio, outcome) = Self::sanitize_play_meta(meta, fallback_dur);
        let context = match meta.context.as_deref() {
            Some(c) if !c.trim().is_empty() => c.trim().to_string(),
            _ => "manual".to_string(),
        };
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let (tid, aid) = if let Some(t) = track {
            (upsert_track_conn(&tx, t)?, t.artist_id)
        } else if let Some(id) = track_id {
            let aid: i64 = tx
                .query_row(
                    "SELECT COALESCE(artist_id, 0) FROM tracks WHERE id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0);
            (id.to_string(), aid)
        } else {
            return Err(anyhow!("Track is required"));
        };
        let run = meta.run_id.as_deref().filter(|id| !id.is_empty())
            .map(str::to_owned).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let session = meta.session_id.as_deref().unwrap_or("");
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM play_history WHERE run_id=?1)",
            params![run], |r| r.get::<_, bool>(0))? {
            drop(tx);
            return Ok(Self::get_track_conn(&conn, &tid));
        }
        tx.execute(
            "UPDATE tracks SET last_played_at = ?1, play_count = play_count + 1 WHERE id = ?2",
            params![now, tid],
        )?;
        tx.execute(
            "INSERT INTO play_history (track_id, played_at, duration_played_sec, track_duration_sec, completion_ratio, outcome, context, run_id, session_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![tid, now, dur_played, track_dur, ratio, outcome, context, run, session],
        )?;
        if context == "wave" || context == "wave-offline" {
            let mood = meta.mood.as_deref().unwrap_or("mix");
            tx.execute(
                "INSERT INTO wave_history (track_id, artist_id, mood, session_id, played_at, outcome, run_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![tid, aid, mood, session, now, outcome, run],
            )?;
        }
        tx.commit()?;
        Ok(Self::get_track_conn(&conn, &tid))
    }

    pub fn record_play_outcome(
        &self, track: Option<&Track>, track_id: Option<&str>, meta: &PlayMeta,
    ) -> Result<Option<Track>> {
        let run = meta.run_id.as_deref().filter(|id| !id.is_empty())
            .ok_or_else(|| anyhow!("Missing runId"))?;
        let tid = track.map(|t| t.id.as_str()).or(track_id).ok_or_else(|| anyhow!("Missing track"))?;
        let context = meta.context.as_deref().unwrap_or("manual");
        let session = meta.session_id.as_deref().unwrap_or("");
        let (seconds, duration, ratio, outcome) =
            Self::sanitize_play_meta(meta, track.map_or(0.0, |t| t.duration_sec));
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "UPDATE play_history SET duration_played_sec=?1, track_duration_sec=?2,
                completion_ratio=?3, outcome=?4
             WHERE run_id=?5 AND track_id=?6 AND context=?7 AND session_id=?8 AND outcome='started'",
            params![seconds, duration, ratio, outcome, run, tid, context, session])?;
        if changed != 0 && matches!(context, "wave" | "wave-offline") {
            tx.execute("UPDATE wave_history SET outcome=?1
                WHERE run_id=?2 AND track_id=?3 AND session_id=?4 AND outcome='started'",
                params![outcome, run, tid, session])?;
        }
        tx.commit()?;
        Ok(Self::get_track_conn(&conn, tid))
    }

    pub fn get_history(&self, limit: i64) -> Vec<HistoryEntry> {
        let safe_limit = limit.clamp(1, 500);
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            r#"
            SELECT ph.id AS history_id, ph.played_at,
                   ph.duration_played_sec, ph.track_duration_sec, ph.completion_ratio, ph.outcome, ph.context, t.*,
                   CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached
            FROM play_history ph
            JOIN tracks t ON t.id = ph.track_id
            LEFT JOIN audio_cache ac ON ac.track_id = t.id
            ORDER BY ph.played_at DESC, ph.run_id DESC
            LIMIT ?1
            "#,
        ) else {
            return vec![];
        };
        stmt.query_map(params![safe_limit], |r| {
            let track = hydrate_track(r)?;
            Ok(HistoryEntry {
                track,
                history_id: r.get("history_id")?,
                played_at: r.get("played_at")?,
                duration_played_sec: r.get::<_, Option<f64>>("duration_played_sec")?.unwrap_or(0.0),
                track_duration_sec: r.get::<_, Option<f64>>("track_duration_sec")?.unwrap_or(0.0),
                completion_ratio: r.get::<_, Option<f64>>("completion_ratio")?.unwrap_or(0.0),
                outcome: r
                    .get::<_, Option<String>>("outcome")?
                    .unwrap_or_else(|| "started".to_string()),
                context: r
                    .get::<_, Option<String>>("context")
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| "manual".to_string()),
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn clear_history(&self) {
        let mut conn = self.conn.lock();
        if let Ok(tx) = conn.transaction() {
            if journal::clear(&tx).is_err() { return; }
            let _ = tx.execute(
                "UPDATE tracks SET last_played_at=NULL, play_count=0 WHERE last_played_at IS NOT NULL OR play_count<>0",
                [],
            );
            let _ = tx.commit();
        };
    }

    pub fn get_dislikes(&self) -> Vec<DislikedItem> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT item_key, kind, track_id, artist_id, title, artist, created_at FROM disliked_items ORDER BY created_at DESC",
        ) else {
            return vec![];
        };
        stmt.query_map([], |r| {
            Ok(DislikedItem {
                item_key: r.get(0)?,
                kind: r.get(1)?,
                track_id: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                artist_id: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                title: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                artist: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                created_at: r.get(6)?,
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn dislike_track(
        &self,
        id: &str,
        title: &str,
        artist: &str,
        artist_id: i64,
    ) -> Result<DislikedItem> {
        let id = id.trim();
        if id.is_empty() {
            return Err(anyhow!("Track id is required"));
        }
        let key = format!("track:{id}");
        let now = now_ms();
        let conn = self.conn.lock();
        conn.execute(
            r#"
            INSERT INTO disliked_items (item_key, kind, track_id, artist_id, title, artist, created_at)
            VALUES (?1, 'track', ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(item_key) DO UPDATE SET
              title = CASE WHEN excluded.title != '' THEN excluded.title ELSE disliked_items.title END,
              artist = CASE WHEN excluded.artist != '' THEN excluded.artist ELSE disliked_items.artist END,
              created_at = excluded.created_at
            "#,
            params![key, id, artist_id, title, artist, now],
        )?;
        let _ = conn.execute(
            "DELETE FROM sync_tombstones WHERE entity_key = ?1",
            params![format!("dislikes:{key}")],
        );
        Ok(DislikedItem {
            item_key: key,
            kind: "track".to_string(),
            track_id: id.to_string(),
            artist_id,
            title: title.to_string(),
            artist: artist.to_string(),
            created_at: now,
        })
    }

    pub fn dislike_artist(&self, artist_id: i64, name: &str) -> Result<DislikedItem> {
        if artist_id <= 0 {
            return Err(anyhow!("artist_id is required"));
        }
        let key = format!("artist:{artist_id}");
        let now = now_ms();
        let display = if name.trim().is_empty() {
            format!("Artist #{artist_id}")
        } else {
            name.trim().to_string()
        };
        let conn = self.conn.lock();
        conn.execute(
            r#"
            INSERT INTO disliked_items (item_key, kind, track_id, artist_id, title, artist, created_at)
            VALUES (?1, 'artist', '', ?2, '', ?3, ?4)
            ON CONFLICT(item_key) DO UPDATE SET
              artist = CASE WHEN excluded.artist != '' THEN excluded.artist ELSE disliked_items.artist END,
              created_at = excluded.created_at
            "#,
            params![key, artist_id, display, now],
        )?;
        let _ = conn.execute(
            "DELETE FROM sync_tombstones WHERE entity_key = ?1",
            params![format!("dislikes:{key}")],
        );
        Ok(DislikedItem {
            item_key: key,
            kind: "artist".to_string(),
            track_id: String::new(),
            artist_id,
            title: String::new(),
            artist: display,
            created_at: now,
        })
    }

    pub fn remove_dislike(&self, item_key: &str) -> bool {
        let key = item_key.trim();
        let conn = self.conn.lock();
        let changes = conn
            .execute(
                "DELETE FROM disliked_items WHERE item_key = ?1",
                params![key],
            )
            .unwrap_or(0);
        if changes > 0 {
            let _ = conn.execute(
                "INSERT INTO sync_tombstones (entity_key, collection, doc_id, deleted_at) VALUES (?1, 'dislikes', ?2, ?3) ON CONFLICT(entity_key) DO UPDATE SET deleted_at = excluded.deleted_at",
                params![format!("dislikes:{key}"), key, now_ms()],
            );
        }
        changes > 0
    }

    pub fn record_tombstone(&self, collection: &str, doc_id: &str, deleted_at: i64) {
        let conn = self.conn.lock();
        let key = format!("{collection}:{doc_id}");
        let _ = conn.execute(
            "INSERT INTO sync_tombstones (entity_key, collection, doc_id, deleted_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(entity_key) DO UPDATE SET deleted_at = excluded.deleted_at",
            params![key, collection, doc_id, deleted_at],
        );
    }

    pub fn clear_tombstone(&self, collection: &str, doc_id: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "DELETE FROM sync_tombstones WHERE entity_key = ?1",
            params![format!("{collection}:{doc_id}")],
        );
    }

    pub fn get_tombstones(&self) -> Vec<Tombstone> {
        let conn = self.conn.lock();
        let Ok(mut stmt) =
            conn.prepare("SELECT entity_key, collection, doc_id, deleted_at FROM sync_tombstones")
        else {
            return vec![];
        };
        stmt.query_map([], |r| {
            Ok(Tombstone {
                entity_key: r.get(0)?,
                collection: r.get(1)?,
                doc_id: r.get(2)?,
                deleted_at: r.get(3)?,
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn get_sync_meta(&self, key: &str) -> Option<String> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT value FROM sync_meta WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn set_sync_meta(&self, key: &str, value: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "INSERT INTO sync_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        );
    }

    pub fn record_search(&self, query: &str) {
        let q = query.trim();
        if q.is_empty() {
            return;
        }
        let conn = self.conn.lock();
        let _ = conn.execute(
            "INSERT INTO search_history (query, updated_at) VALUES (?1, ?2) ON CONFLICT(query) DO UPDATE SET updated_at = excluded.updated_at",
            params![q, now_ms()],
        );
    }

    pub fn get_search_history(&self, limit: i64) -> Vec<SearchHistoryEntry> {
        let safe_limit = limit.clamp(1, 100);
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT query, updated_at FROM search_history ORDER BY updated_at DESC LIMIT ?1",
        ) else {
            return vec![];
        };
        stmt.query_map(params![safe_limit], |r| {
            Ok(SearchHistoryEntry {
                query: r.get(0)?,
                updated_at: r.get(1)?,
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn remove_search_history(&self, query: &str) -> bool {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM search_history WHERE query = ?1",
            params![query.trim()],
        )
        .unwrap_or(0)
            > 0
    }

    pub fn clear_search_history(&self) {
        let conn = self.conn.lock();
        let _ = conn.execute("DELETE FROM search_history", []);
    }

    pub fn get_mapping(&self, track_id: &str) -> Option<SourceMapping> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT track_id, provider, video_id, page_url, stream_url, content_type, byte_len, duration_sec, score, pinned, expires_at, updated_at FROM source_mappings WHERE track_id = ?1",
            params![track_id],
            |r| {
                Ok(SourceMapping {
                    track_id: r.get(0)?,
                    provider: r.get(1)?,
                    video_id: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    page_url: r.get(3)?,
                    stream_url: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    content_type: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    byte_len: r.get::<_, Option<i64>>(6)?.unwrap_or(0),
                    duration_sec: r.get::<_, Option<f64>>(7)?.unwrap_or(0.0),
                    score: r.get::<_, Option<i64>>(8)?.unwrap_or(0),
                    pinned: r.get::<_, Option<i64>>(9)?.unwrap_or(0) != 0,
                    expires_at: r.get::<_, Option<i64>>(10)?.unwrap_or(0),
                    updated_at: r.get::<_, Option<i64>>(11)?.unwrap_or(0),
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn save_mapping(&self, m: &SourceMapping) -> SourceMapping {
        let updated = if m.updated_at > 0 { m.updated_at } else { now_ms() };
        let conn = self.conn.lock();
        let _ = conn.execute(
            r#"
            INSERT INTO source_mappings (
              track_id, provider, video_id, page_url, stream_url, content_type,
              byte_len, duration_sec, score, pinned, expires_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(track_id) DO UPDATE SET
              provider = excluded.provider,
              video_id = excluded.video_id,
              page_url = excluded.page_url,
              stream_url = excluded.stream_url,
              content_type = excluded.content_type,
              byte_len = excluded.byte_len,
              duration_sec = excluded.duration_sec,
              score = excluded.score,
              pinned = excluded.pinned,
              expires_at = excluded.expires_at,
              updated_at = excluded.updated_at
            "#,
            params![
                m.track_id,
                m.provider,
                m.video_id,
                m.page_url,
                m.stream_url,
                m.content_type,
                m.byte_len,
                m.duration_sec,
                m.score,
                i64::from(m.pinned),
                m.expires_at,
                updated,
            ],
        );
        drop(conn);
        self.get_mapping(&m.track_id).unwrap_or_else(|| m.clone())
    }

    pub fn delete_mapping(&self, track_id: &str) -> bool {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM source_mappings WHERE track_id = ?1",
            params![track_id],
        )
        .unwrap_or(0)
            > 0
    }

    pub fn get_audio_cache(&self, track_id: &str) -> Option<AudioCacheEntry> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT track_id, file_name, content_type, byte_len, duration_sec, last_accessed_at, pinned FROM audio_cache WHERE track_id = ?1",
            params![track_id],
            |r| {
                Ok(AudioCacheEntry {
                    track_id: r.get(0)?,
                    file_name: r.get(1)?,
                    content_type: r.get(2)?,
                    byte_len: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                    duration_sec: r.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
                    last_accessed_at: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                    pinned: r.get::<_, Option<i64>>(6)?.unwrap_or(0) != 0,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn touch_audio_cache(&self, track_id: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "UPDATE audio_cache SET last_accessed_at = ?1 WHERE track_id = ?2",
            params![now_ms(), track_id],
        );
    }

    pub fn save_audio_cache(&self, entry: &AudioCacheEntry) -> AudioCacheEntry {
        let accessed = if entry.last_accessed_at > 0 {
            entry.last_accessed_at
        } else {
            now_ms()
        };
        let conn = self.conn.lock();
        let _ = conn.execute(
            r#"
            INSERT INTO audio_cache (
              track_id, file_name, content_type, byte_len, duration_sec, last_accessed_at, pinned
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(track_id) DO UPDATE SET
              file_name = excluded.file_name,
              content_type = excluded.content_type,
              byte_len = excluded.byte_len,
              duration_sec = excluded.duration_sec,
              last_accessed_at = excluded.last_accessed_at,
              pinned = excluded.pinned
            "#,
            params![
                entry.track_id,
                entry.file_name,
                entry.content_type,
                entry.byte_len,
                entry.duration_sec,
                accessed,
                i64::from(entry.pinned),
            ],
        );
        drop(conn);
        self.get_audio_cache(&entry.track_id)
            .unwrap_or_else(|| entry.clone())
    }

    pub fn delete_audio_cache(&self, track_id: &str) -> bool {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM audio_cache WHERE track_id = ?1",
            params![track_id],
        )
        .unwrap_or(0)
            > 0
    }

    pub fn list_audio_cache_lru(&self) -> Vec<AudioCacheEntry> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT track_id, file_name, content_type, byte_len, duration_sec, last_accessed_at, pinned FROM audio_cache WHERE pinned = 0 ORDER BY last_accessed_at ASC",
        ) else {
            return vec![];
        };
        stmt.query_map([], |r| {
            Ok(AudioCacheEntry {
                track_id: r.get(0)?,
                file_name: r.get(1)?,
                content_type: r.get(2)?,
                byte_len: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                duration_sec: r.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
                last_accessed_at: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                pinned: r.get::<_, Option<i64>>(6)?.unwrap_or(0) != 0,
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn audio_cache_stats(&self) -> (i64, i64) {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT COUNT(*) AS count, COALESCE(SUM(byte_len), 0) AS bytes FROM audio_cache",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .unwrap_or((0, 0))
    }

    pub fn get_cached_track_ids(&self) -> Vec<String> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare("SELECT track_id FROM audio_cache") else {
            return vec![];
        };
        stmt.query_map([], |r| r.get(0))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn get_pinned_cached_track_ids(&self) -> Vec<String> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare("SELECT track_id FROM audio_cache WHERE pinned = 1") else {
            return vec![];
        };
        stmt.query_map([], |r| r.get(0))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn get_lyrics_offset(&self, track_id: &str) -> Option<(i64, i64)> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT offset_ms, updated_at FROM lyrics_offsets WHERE track_id = ?1",
            params![track_id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn get_all_lyrics_offsets(&self) -> Vec<(String, i64, i64)> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare("SELECT track_id, offset_ms, updated_at FROM lyrics_offsets") else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        })
        .ok()
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn set_lyrics_offset(&self, track_id: &str, offset_ms: i64, updated_at: Option<i64>) -> (i64, i64) {
        let rounded = offset_ms.clamp(-60000, 60000);
        let ts = updated_at.filter(|&v| v > 0).unwrap_or_else(now_ms);
        let conn = self.conn.lock();
        let _ = conn.execute(
            r#"
            INSERT INTO lyrics_offsets (track_id, offset_ms, updated_at)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(track_id) DO UPDATE SET
              offset_ms = excluded.offset_ms,
              updated_at = excluded.updated_at
            "#,
            params![track_id, rounded, ts],
        );
        let _ = conn.execute(
            "UPDATE lyrics_cache SET offset_ms = ?1, updated_at = ?2 WHERE track_id = ?3",
            params![rounded, ts, track_id],
        );
        (rounded, ts)
    }

    pub fn get_lyrics(&self, track_id: &str) -> Option<LyricsEntry> {
        let saved_offset = self.get_lyrics_offset(track_id).map(|(ms, _)| ms);
        let conn = self.conn.lock();
        let mut entry = conn.query_row(
            "SELECT track_id, synced_lrc, plain_lyrics, instrumental, status, offset_ms, source, updated_at FROM lyrics_cache WHERE track_id = ?1",
            params![track_id],
            |r| {
                Ok(LyricsEntry {
                    track_id: r.get(0)?,
                    synced_lrc: r.get(1)?,
                    plain_lyrics: r.get(2)?,
                    instrumental: r.get::<_, Option<i64>>(3)?.unwrap_or(0) != 0,
                    status: r.get(4)?,
                    offset_ms: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                    source: r
                        .get::<_, Option<String>>(6)?
                        .unwrap_or_else(|| "lrclib".to_string()),
                    updated_at: Some(r.get::<_, Option<i64>>(7)?.unwrap_or(0)),
                })
            },
        )
        .optional()
        .ok()
        .flatten()?;
        if let Some(ms) = saved_offset {
            entry.offset_ms = ms;
        }
        Some(entry)
    }

    pub fn save_lyrics(&self, entry: &LyricsEntry) -> LyricsEntry {
        let updated = entry.updated_at.filter(|&v| v > 0).unwrap_or_else(now_ms);
        let offset_ms = self
            .get_lyrics_offset(&entry.track_id)
            .map(|(ms, _)| ms)
            .unwrap_or(entry.offset_ms);
        let conn = self.conn.lock();
        let _ = conn.execute(
            r#"
            INSERT INTO lyrics_cache (
              track_id, synced_lrc, plain_lyrics, instrumental, status, offset_ms, source, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(track_id) DO UPDATE SET
              synced_lrc = excluded.synced_lrc,
              plain_lyrics = excluded.plain_lyrics,
              instrumental = excluded.instrumental,
              status = excluded.status,
              offset_ms = excluded.offset_ms,
              source = excluded.source,
              updated_at = excluded.updated_at
            "#,
            params![
                entry.track_id,
                entry.synced_lrc,
                entry.plain_lyrics,
                i64::from(entry.instrumental),
                entry.status,
                offset_ms,
                entry.source,
                updated,
            ],
        );
        drop(conn);
        self.get_lyrics(&entry.track_id)
            .unwrap_or_else(|| entry.clone())
    }

    pub fn update_lyrics_offset(&self, track_id: &str, offset_ms: i64) -> Option<LyricsEntry> {
        let (rounded, ts) = self.set_lyrics_offset(track_id, offset_ms, None);
        Some(self.get_lyrics(track_id).unwrap_or(LyricsEntry {
            track_id: track_id.to_string(),
            synced_lrc: None,
            plain_lyrics: None,
            instrumental: false,
            status: "not_found".to_string(),
            offset_ms: rounded,
            source: "lrclib".to_string(),
            updated_at: Some(ts),
        }))
    }

    pub fn merge_collections<F>(&self, data: &backup::ModeCollection, available: F) -> Result<usize>
    where
        F: Fn(&str) -> bool,
    {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut count: usize = 0;
        let mut imported = HashSet::new();
        let favorites: HashSet<&str> = data.favorites.iter().map(|s| s.as_str()).collect();

        for track in &data.tracks {
            let local = track.source == "local";
            if local && !available(&track.id) {
                continue;
            }
            let existing = Self::get_track_conn(&tx, &track.id);
            let job_id = if local {
                Some(track.id.clone())
            } else {
                track
                    .job_id
                    .as_deref()
                    .filter(|jid| available(jid))
                    .map(|s| s.to_string())
            };
            if existing.is_none() {
                let mut t = track.clone();
                t.job_id = job_id;
                t.is_favorite = false;
                upsert_track_conn(&tx, &t)?;
            } else if let (Some(jid), Some(ex)) = (job_id, &existing) {
                if ex.job_id.is_none() {
                    tx.execute(
                        "UPDATE tracks SET job_id = ?1 WHERE id = ?2",
                        params![jid, track.id],
                    )?;
                }
            }
            if favorites.contains(track.id.as_str())
                && !existing.as_ref().map(|e| e.is_favorite).unwrap_or(false)
            {
                tx.execute(
                    "UPDATE tracks SET is_favorite = 1 WHERE id = ?1",
                    params![track.id],
                )?;
                count += 1;
            }
            imported.insert(track.id.clone());
        }

        let now = now_ms();
        for (i, id) in data.saved.iter().enumerate() {
            if imported.contains(id) {
                let ch = tx.execute(
                    "INSERT OR IGNORE INTO saved_tracks(track_id,saved_at) VALUES (?1,?2)",
                    params![id, now - i as i64],
                )?;
                count += ch;
            }
        }

        for p in &data.playlists {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM playlists WHERE id=?1",
                    params![p.id],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_some() {
                continue;
            }
            tx.execute(
                "INSERT INTO playlists (id, title, description, cover_url, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![p.id, p.title, p.description, p.cover_url, p.created_at, p.updated_at],
            )?;
            let mut idx = 0i64;
            for id in &p.ids {
                if imported.contains(id) {
                    tx.execute(
                        "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position, added_at) VALUES (?1, ?2, ?3, ?4)",
                        params![p.id, id, idx, p.updated_at],
                    )?;
                    idx += 1;
                }
            }
            count += 1;
        }

        for a in &data.artists {
            let ch = tx.execute(
                "INSERT OR IGNORE INTO followed_artists(artist_id,name,picture_url,followed_at) VALUES (?1,?2,?3,?4)",
                params![a.artist_id, a.name, a.picture_url, a.followed_at],
            )?;
            count += ch;
        }

        for a in &data.albums {
            let ch = tx.execute(
                "INSERT OR IGNORE INTO saved_albums(album_id,title,artist,artist_id,cover_url,release_date,saved_at) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![a.album_id, a.title, a.artist, a.artist_id, a.cover_url, a.release_date, a.saved_at],
            )?;
            count += ch;
            if let Some(refs) = &a.tracks {
                if !refs.is_empty() {
                    let has: Option<i64> = tx
                        .query_row(
                            "SELECT 1 FROM album_tracks WHERE album_id = ?1 LIMIT 1",
                            params![a.album_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if has.is_none() {
                        for (idx, r) in refs.iter().enumerate() {
                            if !imported.contains(&r.id) {
                                continue;
                            }
                            let disc = r.disc_number.unwrap_or(1).max(1);
                            let pos = r
                                .track_position
                                .filter(|&p| p > 0)
                                .unwrap_or((idx + 1) as i64);
                            tx.execute(
                                "INSERT INTO album_tracks (album_id, track_id, disc_number, track_position) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(album_id, track_id) DO UPDATE SET disc_number = excluded.disc_number, track_position = excluded.track_position",
                                params![a.album_id, r.id, disc, pos],
                            )?;
                        }
                    }
                }
            }
        }

        tx.commit()?;
        Ok(count)
    }

    // --- Taste Artists (Settings recommendation seeds) ---

    pub fn get_taste_artists(&self) -> Vec<TasteArtist> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT artist_id, name, picture_url, position FROM taste_artists ORDER BY position ASC, added_at DESC, artist_id",
        ) else {
            return vec![];
        };
        stmt.query_map([], |r| {
            Ok(TasteArtist {
                id: r.get(0)?,
                name: r.get(1)?,
                picture_url: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                position: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn set_taste_artists(&self, artists: &[TasteArtist]) -> Result<Vec<TasteArtist>> {
        let now = now_ms();
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let prev_followed: Vec<i64> = {
            let mut stmt = tx.prepare("SELECT artist_id FROM followed_artists")?;
            let ids: Vec<i64> = stmt.query_map([], |r| r.get(0))?.flatten().collect();
            ids
        };
        tx.execute("DELETE FROM taste_artists", [])?;
        let mut seen = HashSet::new();
        let mut saved = Vec::new();
        for (pos, a) in artists.iter().enumerate() {
            if a.id <= 0 || !seen.insert(a.id) || saved.len() >= 500 {
                continue;
            }
            let name = if a.name.trim().is_empty() {
                format!("Artist #{}", a.id)
            } else {
                a.name.trim().to_string()
            };
            tx.execute(
                "INSERT INTO taste_artists (artist_id, name, picture_url, position, added_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![a.id, name, a.picture_url, pos as i64, now],
            )?;
            tx.execute(
                r#"
                INSERT INTO followed_artists (artist_id, name, picture_url, followed_at)
                VALUES (?1, ?2, ?3, ?4)
                ON CONFLICT(artist_id) DO UPDATE SET
                  name = excluded.name,
                  picture_url = CASE WHEN excluded.picture_url != '' THEN excluded.picture_url ELSE followed_artists.picture_url END
                "#,
                params![a.id, name, a.picture_url, now],
            )?;
            let _ = tx.execute(
                "DELETE FROM sync_tombstones WHERE entity_key = ?1",
                params![format!("followedArtists:{}", a.id)],
            );
            saved.push(TasteArtist {
                id: a.id,
                name,
                picture_url: a.picture_url.clone(),
                position: pos as i64,
            });
        }
        // Unfollow artists removed from taste_artists so subscriptions always match
        for old_id in prev_followed {
            if !seen.contains(&old_id) {
                tx.execute(
                    "DELETE FROM followed_artists WHERE artist_id = ?1",
                    params![old_id],
                )?;
                let _ = tx.execute(
                    "INSERT INTO sync_tombstones (entity_key, collection, doc_id, deleted_at) VALUES (?1, 'followedArtists', ?2, ?3) ON CONFLICT(entity_key) DO UPDATE SET deleted_at = excluded.deleted_at",
                    params![format!("followedArtists:{old_id}"), old_id.to_string(), now],
                );
            }
        }
        tx.commit()?;
        Ok(saved)
    }

    // --- Wave Memory & Anti-Repetition ---

    pub fn record_wave_served(&self, tracks: &[Track], mood: &str, session_id: &str) {
        if tracks.is_empty() {
            return;
        }
        let now = now_ms();
        let mut conn = self.conn.lock();
        if let Ok(tx) = conn.transaction() {
            for t in tracks.iter().take(40) {
                if t.id.is_empty() {
                    continue;
                }
                let _ = tx.execute(
                    "INSERT INTO wave_history (track_id, artist_id, mood, session_id, played_at, outcome) VALUES (?1, ?2, ?3, ?4, ?5, 'queued')",
                    params![t.id, t.artist_id, mood, session_id, now],
                );
            }
            // Keep wave_history lean: trim entries older than 90 days
            let cutoff = now - 90 * 24 * 60 * 60 * 1000;
            let _ = tx.execute("DELETE FROM wave_history WHERE played_at < ?1", params![cutoff]);
            let _ = tx.commit();
        };
    }

    pub fn get_wave_recent_track_ids(&self, since_ms: i64, limit: i64) -> Vec<String> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT DISTINCT track_id FROM wave_history WHERE outcome IN ('played','completed') AND played_at >= ?1 ORDER BY played_at DESC LIMIT ?2",
        ) else {
            return vec![];
        };
        stmt.query_map(params![since_ms, limit.clamp(1, 1000)], |r| r.get::<_, String>(0))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn wave_reactions(&self, session: &str, since_ms: i64) -> Vec<(Track, String, bool)> {
        if session.is_empty() { return vec![]; }
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            r#"SELECT t.*, p.outcome AS reaction,
                 (EXISTS (SELECT 1 FROM followed_artists f WHERE f.artist_id=t.artist_id)
                  OR EXISTS (SELECT 1 FROM play_history old JOIN tracks prior ON old.track_id=prior.id
                    WHERE old.id<p.id AND prior.artist_id=t.artist_id
                      AND old.outcome IN ('played','completed'))) AS familiar
               FROM play_history p JOIN tracks t ON p.track_id=t.id
               WHERE p.session_id=?1 AND p.played_at>=?2 AND p.context='wave'
                 AND p.outcome IN ('played','completed','early_skip','mid_skip')
               ORDER BY p.id DESC LIMIT 32"#,
        ) else { return vec![]; };
        stmt.query_map(params![session, since_ms], |r| {
            Ok((hydrate_track(r)?, r.get("reaction")?, r.get("familiar")?))
        }).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    pub fn session_skips(&self, session: &str, since_ms: i64) -> HashSet<String> {
        if session.is_empty() { return HashSet::new(); }
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            r#"
            SELECT DISTINCT p.track_id FROM play_history p
            WHERE p.session_id=?1 AND p.context='wave' AND p.played_at>=?2
              AND p.outcome IN ('early_skip','mid_skip')
              AND NOT EXISTS (SELECT 1 FROM play_history newer WHERE newer.id>p.id
                AND newer.track_id=p.track_id AND (newer.context='manual'
                  OR newer.outcome IN ('played','completed')))
            "#,
        ) else {
            return HashSet::new();
        };
        stmt.query_map(params![session, since_ms], |r| r.get::<_, String>(0))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn get_wave_recent_artist_counts(&self, since_ms: i64) -> HashMap<i64, i64> {
        let conn = self.conn.lock();
        let mut out = HashMap::new();
        let Ok(mut stmt) = conn.prepare(
            "SELECT artist_id, COUNT(*) FROM wave_history WHERE outcome IN ('played','completed') AND artist_id > 0 AND played_at >= ?1 GROUP BY artist_id",
        ) else {
            return out;
        };
        if let Ok(rows) = stmt.query_map(params![since_ms], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        }) {
            for (aid, cnt) in rows.flatten() {
                out.insert(aid, cnt);
            }
        }
        out
    }

    pub fn get_all_heard_track_ids(&self, limit: i64) -> Vec<String> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            r#"
            SELECT DISTINCT track_id FROM (
              SELECT id AS track_id FROM tracks WHERE is_favorite = 1
              UNION
              SELECT track_id FROM play_history WHERE outcome IN ('played','completed','mid_skip')
              UNION
              SELECT track_id FROM playlist_tracks
            ) LIMIT ?1
            "#,
        ) else {
            return vec![];
        };
        stmt.query_map(params![limit.clamp(1, 5000)], |r| r.get::<_, String>(0))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    // --- Artist Graph & Track Audio Features Cache ---

    pub fn get_cached_graph_neighbors_by_source(
        &self,
        artist_id: i64,
        source: &str,
        max_age_ms: i64,
    ) -> Vec<GraphNeighbor> {
        let min_ts = now_ms() - max_age_ms;
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            r#"
            SELECT related_artist_id, related_name, related_picture, weight, source
            FROM artist_graph_cache
            WHERE artist_id = ?1 AND source = ?2 AND updated_at >= ?3
            ORDER BY weight DESC
            "#,
        ) else {
            return vec![];
        };
        stmt.query_map(params![artist_id, source, min_ts], |r| {
            Ok(GraphNeighbor {
                artist_id: r.get(0)?,
                name: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                picture_url: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                weight: r.get::<_, Option<f64>>(3)?.unwrap_or(1.0),
                source: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn get_cached_graph_neighbors(
        &self,
        artist_id: i64,
        max_age_ms: i64,
    ) -> Vec<GraphNeighbor> {
        let min_ts = now_ms() - max_age_ms;
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            r#"
            SELECT related_artist_id, MAX(related_name), MAX(related_picture), SUM(weight) AS w, MAX(source)
            FROM artist_graph_cache
            WHERE artist_id = ?1 AND updated_at >= ?2
            GROUP BY related_artist_id
            ORDER BY w DESC
            "#,
        ) else {
            return vec![];
        };
        stmt.query_map(params![artist_id, min_ts], |r| {
            Ok(GraphNeighbor {
                artist_id: r.get(0)?,
                name: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                picture_url: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                weight: r.get::<_, Option<f64>>(3)?.unwrap_or(1.0),
                source: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn get_wave_radio_cache(&self, seed_key: &str, max_age_ms: i64) -> Option<Vec<Track>> {
        let min_ts = now_ms() - max_age_ms;
        let conn = self.conn.lock();
        let raw: Option<String> = conn
            .query_row(
                "SELECT tracks_json FROM wave_radio_cache WHERE seed_key = ?1 AND updated_at >= ?2",
                params![seed_key, min_ts],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        raw.and_then(|s| serde_json::from_str::<Vec<Track>>(&s).ok())
    }

    pub fn save_wave_radio_cache(&self, seed_key: &str, source: &str, tracks: &[Track]) {
        if seed_key.is_empty() {
            return;
        }
        let Ok(json_str) = serde_json::to_string(tracks) else {
            return;
        };
        let conn = self.conn.lock();
        let _ = conn.execute(
            r#"
            INSERT INTO wave_radio_cache (seed_key, source, tracks_json, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(seed_key) DO UPDATE SET
              source = excluded.source,
              tracks_json = excluded.tracks_json,
              updated_at = excluded.updated_at
            "#,
            params![seed_key, source, json_str, now_ms()],
        );
    }

    pub fn get_genius_cache(&self, track_id: &str) -> Option<GeniusCacheEntry> {
        let conn = self.conn.lock();
        conn.query_row(
            r#"
            SELECT track_id, song_id, title, artist, url, about, lyrics_html, lines_json, annotations_json, status, source, updated_at
            FROM genius_cache WHERE track_id = ?1
            "#,
            params![track_id],
            |r| {
                Ok(GeniusCacheEntry {
                    track_id: r.get(0)?,
                    song_id: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                    title: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    artist: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    url: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    about: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    lyrics_html: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                    lines_json: r
                        .get::<_, Option<String>>(7)?
                        .unwrap_or_else(|| "[]".to_string()),
                    annotations_json: r
                        .get::<_, Option<String>>(8)?
                        .unwrap_or_else(|| "{}".to_string()),
                    status: r.get(9)?,
                    source: r
                        .get::<_, Option<String>>(10)?
                        .unwrap_or_else(|| "genius".to_string()),
                    updated_at: r.get::<_, Option<i64>>(11)?.unwrap_or(0),
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn save_genius_cache(&self, entry: &GeniusCacheEntry) {
        if entry.track_id.is_empty() {
            return;
        }
        let ts = if entry.updated_at > 0 {
            entry.updated_at
        } else {
            now_ms()
        };
        let conn = self.conn.lock();
        let _ = conn.execute(
            r#"
            INSERT INTO genius_cache (
              track_id, song_id, title, artist, url, about, lyrics_html, lines_json, annotations_json, status, source, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(track_id) DO UPDATE SET
              song_id = excluded.song_id,
              title = excluded.title,
              artist = excluded.artist,
              url = excluded.url,
              about = excluded.about,
              lyrics_html = excluded.lyrics_html,
              lines_json = excluded.lines_json,
              annotations_json = excluded.annotations_json,
              status = excluded.status,
              source = excluded.source,
              updated_at = excluded.updated_at
            "#,
            params![
                entry.track_id,
                entry.song_id,
                entry.title,
                entry.artist,
                entry.url,
                entry.about,
                entry.lyrics_html,
                entry.lines_json,
                entry.annotations_json,
                entry.status,
                entry.source,
                ts,
            ],
        );
    }

    pub fn get_instrumental_track_ids(&self, track_ids: &[String]) -> HashSet<String> {
        let mut out = HashSet::new();
        if track_ids.is_empty() {
            return out;
        }
        let conn = self.conn.lock();
        let Ok(mut stmt) =
            conn.prepare("SELECT track_id FROM lyrics_cache WHERE track_id = ?1 AND instrumental = 1")
        else {
            return out;
        };
        for tid in track_ids {
            if stmt.query_row(params![tid], |r| r.get::<_, String>(0)).is_ok() {
                out.insert(tid.clone());
            }
        }
        out
    }

    pub fn save_graph_neighbors(
        &self,
        artist_id: i64,
        source: &str,
        neighbors: &[GraphNeighbor],
    ) {
        if artist_id <= 0 || neighbors.is_empty() {
            return;
        }
        let now = now_ms();
        let mut conn = self.conn.lock();
        if let Ok(tx) = conn.transaction() {
            for n in neighbors {
                if n.artist_id <= 0 || n.artist_id == artist_id {
                    continue;
                }
                let _ = tx.execute(
                    r#"
                    INSERT INTO artist_graph_cache (artist_id, related_artist_id, related_name, related_picture, source, weight, updated_at)
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                    ON CONFLICT(artist_id, related_artist_id, source) DO UPDATE SET
                      related_name = CASE WHEN excluded.related_name != '' THEN excluded.related_name ELSE artist_graph_cache.related_name END,
                      related_picture = CASE WHEN excluded.related_picture != '' THEN excluded.related_picture ELSE artist_graph_cache.related_picture END,
                      weight = excluded.weight,
                      updated_at = excluded.updated_at
                    "#,
                    params![artist_id, n.artist_id, n.name, n.picture_url, source, n.weight, now],
                );
            }
            let _ = tx.commit();
        };
    }

    pub fn get_track_features_batch(&self, track_ids: &[String]) -> HashMap<String, TrackFeatures> {
        let mut out = HashMap::new();
        if track_ids.is_empty() {
            return out;
        }
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            "SELECT track_id, bpm, gain, release_year, rank, tags_json FROM track_features_cache WHERE track_id = ?1",
        ) else {
            return out;
        };
        for tid in track_ids {
            if let Ok(Some(f)) = stmt
                .query_row(params![tid], |r| {
                    let tags_raw: String = r.get::<_, Option<String>>(5)?.unwrap_or_default();
                    let tags: Vec<String> = serde_json::from_str(&tags_raw).unwrap_or_default();
                    Ok(TrackFeatures {
                        track_id: r.get(0)?,
                        bpm: r.get::<_, Option<f64>>(1)?.unwrap_or(0.0),
                        gain: r.get::<_, Option<f64>>(2)?.unwrap_or(0.0),
                        release_year: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                        rank: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                        tags,
                    })
                })
                .optional()
            {
                out.insert(tid.clone(), f);
            }
        }
        out
    }

    pub fn save_track_features(&self, feat: &TrackFeatures) {
        if feat.track_id.is_empty() {
            return;
        }
        let now = now_ms();
        let tags_json = serde_json::to_string(&feat.tags).unwrap_or_else(|_| "[]".into());
        let conn = self.conn.lock();
        let _ = conn.execute(
            r#"
            INSERT INTO track_features_cache (track_id, bpm, gain, release_year, rank, tags_json, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(track_id) DO UPDATE SET
              bpm = CASE WHEN excluded.bpm > 0 THEN excluded.bpm ELSE track_features_cache.bpm END,
              gain = CASE WHEN excluded.gain != 0 THEN excluded.gain ELSE track_features_cache.gain END,
              release_year = CASE WHEN excluded.release_year > 0 THEN excluded.release_year ELSE track_features_cache.release_year END,
              rank = CASE WHEN excluded.rank > 0 THEN excluded.rank ELSE track_features_cache.rank END,
              tags_json = CASE WHEN excluded.tags_json != '[]' THEN excluded.tags_json ELSE track_features_cache.tags_json END,
              updated_at = excluded.updated_at
            "#,
            params![
                feat.track_id,
                feat.bpm,
                feat.gain,
                feat.release_year,
                feat.rank,
                tags_json,
                now
            ],
        );
    }

    // --- Cross-Service Identities, Evidence Links & Reversible Migrations ---

    pub fn upsert_entity_identity(&self, entry: &EntityIdentity) {
        if entry.entity_type.is_empty() || entry.service.is_empty() || entry.native_id.is_empty() {
            return;
        }
        let ts = if entry.updated_at > 0 {
            entry.updated_at
        } else {
            now_ms()
        };
        let extra = if entry.extra_json.trim().is_empty() {
            "{}"
        } else {
            entry.extra_json.as_str()
        };
        let algo = if entry.algo_version.trim().is_empty() {
            "1.1.6"
        } else {
            entry.algo_version.as_str()
        };
        let conn = self.conn.lock();
        let _ = conn.execute(
            r#"
            INSERT INTO entity_identities (
              entity_type, service, native_id, encoded_id, track_id, canonical_id,
              display_name, source_url, extra_json, algo_version, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
            ON CONFLICT(entity_type, service, native_id) DO UPDATE SET
              encoded_id = CASE WHEN excluded.encoded_id > 0 THEN excluded.encoded_id ELSE entity_identities.encoded_id END,
              track_id = CASE WHEN excluded.track_id != '' THEN excluded.track_id ELSE entity_identities.track_id END,
              canonical_id = CASE WHEN excluded.canonical_id != '' THEN excluded.canonical_id ELSE entity_identities.canonical_id END,
              display_name = CASE WHEN excluded.display_name != '' THEN excluded.display_name ELSE entity_identities.display_name END,
              source_url = CASE WHEN excluded.source_url != '' THEN excluded.source_url ELSE entity_identities.source_url END,
              extra_json = CASE WHEN excluded.extra_json != '{}' THEN excluded.extra_json ELSE entity_identities.extra_json END,
              algo_version = excluded.algo_version,
              updated_at = excluded.updated_at
            "#,
            params![
                entry.entity_type,
                entry.service,
                entry.native_id,
                entry.encoded_id,
                entry.track_id,
                entry.canonical_id,
                entry.display_name,
                entry.source_url,
                extra,
                algo,
                ts,
            ],
        );
    }

    pub fn get_entity_identity(
        &self,
        entity_type: &str,
        service: &str,
        native_id: &str,
    ) -> Option<EntityIdentity> {
        let conn = self.conn.lock();
        conn.query_row(
            r#"
            SELECT entity_type, service, native_id, encoded_id, track_id, canonical_id,
                   display_name, source_url, extra_json, algo_version, updated_at
            FROM entity_identities
            WHERE entity_type = ?1 AND service = ?2 AND native_id = ?3
            "#,
            params![entity_type, service, native_id],
            Self::row_to_identity,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn get_entity_identity_by_encoded(
        &self,
        entity_type: &str,
        encoded_id: i64,
    ) -> Option<EntityIdentity> {
        if encoded_id <= 0 {
            return None;
        }
        let conn = self.conn.lock();
        conn.query_row(
            r#"
            SELECT entity_type, service, native_id, encoded_id, track_id, canonical_id,
                   display_name, source_url, extra_json, algo_version, updated_at
            FROM entity_identities
            WHERE entity_type = ?1 AND encoded_id = ?2
            ORDER BY updated_at DESC
            LIMIT 1
            "#,
            params![entity_type, encoded_id],
            Self::row_to_identity,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn get_entity_identity_by_track_id(&self, track_id: &str) -> Option<EntityIdentity> {
        let conn = self.conn.lock();
        conn.query_row(
            r#"
            SELECT entity_type, service, native_id, encoded_id, track_id, canonical_id,
                   display_name, source_url, extra_json, algo_version, updated_at
            FROM entity_identities
            WHERE entity_type = 'track' AND track_id = ?1
            LIMIT 1
            "#,
            params![track_id],
            Self::row_to_identity,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn list_entity_identities(&self, entity_type: Option<&str>) -> Vec<EntityIdentity> {
        let conn = self.conn.lock();
        let sql = if entity_type.is_some() {
            "SELECT entity_type, service, native_id, encoded_id, track_id, canonical_id, display_name, source_url, extra_json, algo_version, updated_at FROM entity_identities WHERE entity_type = ?1 ORDER BY updated_at DESC"
        } else {
            "SELECT entity_type, service, native_id, encoded_id, track_id, canonical_id, display_name, source_url, extra_json, algo_version, updated_at FROM entity_identities ORDER BY updated_at DESC"
        };
        let Ok(mut stmt) = conn.prepare(sql) else {
            return vec![];
        };
        if let Some(et) = entity_type {
            stmt.query_map(params![et], Self::row_to_identity)
                .map(|it| it.flatten().collect())
                .unwrap_or_default()
        } else {
            stmt.query_map([], Self::row_to_identity)
                .map(|it| it.flatten().collect())
                .unwrap_or_default()
        }
    }

    pub fn list_identities_by_canonical(
        &self,
        entity_type: &str,
        canonical_id: &str,
    ) -> Vec<EntityIdentity> {
        if canonical_id.is_empty() {
            return vec![];
        }
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            r#"
            SELECT entity_type, service, native_id, encoded_id, track_id, canonical_id,
                   display_name, source_url, extra_json, algo_version, updated_at
            FROM entity_identities
            WHERE entity_type = ?1 AND canonical_id = ?2
            ORDER BY updated_at DESC
            "#,
        ) else {
            return vec![];
        };
        stmt.query_map(params![entity_type, canonical_id], Self::row_to_identity)
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn delete_entity_identity(&self, entity_type: &str, service: &str, native_id: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "DELETE FROM entity_identities WHERE entity_type = ?1 AND service = ?2 AND native_id = ?3",
            params![entity_type, service, native_id],
        );
    }

    fn row_to_identity(r: &Row<'_>) -> rusqlite::Result<EntityIdentity> {
        Ok(EntityIdentity {
            entity_type: r.get(0)?,
            service: r.get(1)?,
            native_id: r.get(2)?,
            encoded_id: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
            track_id: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            canonical_id: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
            display_name: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
            source_url: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
            extra_json: r.get::<_, Option<String>>(8)?.unwrap_or_else(|| "{}".into()),
            algo_version: r.get::<_, Option<String>>(9)?.unwrap_or_else(|| "1.1.6".into()),
            updated_at: r.get::<_, Option<i64>>(10)?.unwrap_or(0),
        })
    }

    pub fn save_identity_link(&self, link: &IdentityLink) {
        if link.entity_type.is_empty() || link.left_key.is_empty() || link.right_key.is_empty() {
            return;
        }
        let (left, right) = if link.left_key <= link.right_key {
            (link.left_key.as_str(), link.right_key.as_str())
        } else {
            (link.right_key.as_str(), link.left_key.as_str())
        };
        let ts = if link.created_at > 0 {
            link.created_at
        } else {
            now_ms()
        };
        let conn = self.conn.lock();
        let _ = conn.execute(
            r#"
            INSERT INTO identity_links (
              entity_type, left_key, right_key, canonical_id, confidence, evidence_json, algo_version, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(entity_type, left_key, right_key) DO UPDATE SET
              canonical_id = excluded.canonical_id,
              confidence = excluded.confidence,
              evidence_json = excluded.evidence_json,
              algo_version = excluded.algo_version,
              created_at = excluded.created_at
            "#,
            params![
                link.entity_type,
                left,
                right,
                link.canonical_id,
                link.confidence,
                link.evidence_json,
                link.algo_version,
                ts,
            ],
        );
    }

    pub fn get_identity_links_for_key(&self, entity_type: &str, key: &str) -> Vec<IdentityLink> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            r#"
            SELECT entity_type, left_key, right_key, canonical_id, confidence, evidence_json, algo_version, created_at
            FROM identity_links
            WHERE entity_type = ?1 AND (left_key = ?2 OR right_key = ?2)
            ORDER BY confidence DESC, created_at DESC
            "#,
        ) else {
            return vec![];
        };
        stmt.query_map(params![entity_type, key], Self::row_to_link)
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn delete_identity_link(&self, entity_type: &str, left_key: &str, right_key: &str) {
        let (left, right) = if left_key <= right_key {
            (left_key, right_key)
        } else {
            (right_key, left_key)
        };
        let conn = self.conn.lock();
        let _ = conn.execute(
            "DELETE FROM identity_links WHERE entity_type = ?1 AND left_key = ?2 AND right_key = ?3",
            params![entity_type, left, right],
        );
    }

    fn row_to_link(r: &Row<'_>) -> rusqlite::Result<IdentityLink> {
        Ok(IdentityLink {
            entity_type: r.get(0)?,
            left_key: r.get(1)?,
            right_key: r.get(2)?,
            canonical_id: r.get(3)?,
            confidence: r.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
            evidence_json: r.get::<_, Option<String>>(5)?.unwrap_or_else(|| "[]".into()),
            algo_version: r.get::<_, Option<String>>(6)?.unwrap_or_else(|| "1.1.6".into()),
            created_at: r.get::<_, Option<i64>>(7)?.unwrap_or(0),
        })
    }

    pub fn get_all_tracks(&self) -> Vec<Track> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(
            r#"
            SELECT t.*, CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached
            FROM tracks t
            LEFT JOIN audio_cache ac ON ac.track_id = t.id
            ORDER BY t.added_at DESC, t.id ASC
            "#,
        ) else {
            return vec![];
        };
        stmt.query_map([], hydrate_track)
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn backup_database_to(&self, backup_path: &Path) -> Result<()> {
        if let Some(parent) = backup_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if backup_path.exists() {
            std::fs::remove_file(backup_path)?;
        }
        let conn = self.conn.lock();
        conn.execute(
            "VACUUM INTO ?1",
            params![backup_path.to_string_lossy().as_ref()],
        )?;
        Ok(())
    }

    pub fn save_migration_run(&self, record: &MigrationRunRecord) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            r#"
            INSERT INTO migration_runs (
              run_id, algo_version, status, backup_path, report_json, changes_json, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(run_id) DO UPDATE SET
              status = excluded.status,
              backup_path = excluded.backup_path,
              report_json = excluded.report_json,
              changes_json = excluded.changes_json,
              updated_at = excluded.updated_at
            "#,
            params![
                record.run_id,
                record.algo_version,
                record.status,
                record.backup_path,
                record.report_json,
                record.changes_json,
                record.created_at,
                record.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_migration_run(&self, run_id: &str) -> Option<MigrationRunRecord> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT run_id, algo_version, status, backup_path, report_json, changes_json, created_at, updated_at FROM migration_runs WHERE run_id = ?1",
            params![run_id],
            Self::row_to_migration,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn get_latest_migration_run(&self) -> Option<MigrationRunRecord> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT run_id, algo_version, status, backup_path, report_json, changes_json, created_at, updated_at FROM migration_runs ORDER BY created_at DESC LIMIT 1",
            [],
            Self::row_to_migration,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn update_migration_run_status(&self, run_id: &str, status: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE migration_runs SET status = ?1, updated_at = ?2 WHERE run_id = ?3",
            params![status, now_ms(), run_id],
        )?;
        Ok(())
    }

    fn row_to_migration(r: &Row<'_>) -> rusqlite::Result<MigrationRunRecord> {
        Ok(MigrationRunRecord {
            run_id: r.get(0)?,
            algo_version: r.get(1)?,
            status: r.get(2)?,
            backup_path: r.get(3)?,
            report_json: r.get(4)?,
            changes_json: r.get(5)?,
            created_at: r.get(6)?,
            updated_at: r.get(7)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn run_outcomes_do_not_cross_contexts_or_profiles() {
        let dir = tempdir().unwrap();
        let db = MusicDb::open(dir.path(), "listener").unwrap();
        let other_dir = tempdir().unwrap();
        let other = MusicDb::open(other_dir.path(), "listener").unwrap();
        let t = Track { id: "ym:1".into(), title: "Test".into(), artist: "A".into(),
            source: "yandex".into(), artist_id: 7, ..Default::default() };
        let mut wave = PlayMeta { run_id: Some("first".into()), session_id: Some("s".into()),
            context: Some("wave".into()), ..Default::default() };
        let manual = PlayMeta { run_id: Some("second".into()), ..Default::default() };
        db.upsert_track(&t).unwrap();
        db.record_wave_served(std::slice::from_ref(&t), "any", "s");
        assert!(db.get_all_heard_track_ids(50).is_empty());
        assert!(db.get_wave_recent_track_ids(0, 50).is_empty());
        assert!(db.get_wave_recent_artist_counts(0).is_empty());
        db.record_play(Some(&t), None, &wave).unwrap();
        db.record_play(Some(&t), None, &manual).unwrap();
        db.record_play(Some(&t), None, &wave).unwrap();
        other.record_play(Some(&t), None, &wave).unwrap();
        wave.outcome = Some("early_skip".into());
        wave.session_id = Some("wrong".into());
        db.record_play_outcome(Some(&t), None, &wave).unwrap();
        assert!(db.get_history(10).iter().all(|h| h.outcome == "started"));
        wave.session_id = Some("s".into());
        db.record_play_outcome(Some(&t), None, &wave).unwrap();
        wave.outcome = Some("completed".into());
        db.record_play_outcome(Some(&t), None, &wave).unwrap();
        drop(db);
        let db = MusicDb::open(dir.path(), "listener").unwrap();
        let history = db.get_history(10);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].outcome, "started");
        assert_eq!(history[1].outcome, "early_skip");
        assert_eq!(other.get_history(10)[0].outcome, "started");
        assert!(db.session_skips("s", 0).is_empty(), "a later manual play overrides a skip");
        assert_eq!(db.conn.lock().query_row("SELECT outcome FROM wave_history WHERE run_id='first'", [],
            |r| r.get::<_, String>(0)).unwrap(), "early_skip");
        wave.run_id = Some("third".into());
        wave.outcome = Some("started".into());
        db.record_play(Some(&t), None, &wave).unwrap();
        wave.outcome = Some("mid_skip".into());
        db.record_play_outcome(Some(&t), None, &wave).unwrap();
        assert!(db.session_skips("s", 0).contains(&t.id));
        assert!(db.session_skips("another", 0).is_empty());
        assert!(db.session_skips("s", now_ms() + 1).is_empty());
        assert_eq!(db.wave_reactions("s", 0).first().unwrap().1, "mid_skip");
        assert!(db.wave_reactions("another", 0).is_empty());
        assert!(other.wave_reactions("s", 0).is_empty());
        drop(db);
        let reopened = MusicDb::open(dir.path(), "listener").unwrap();
        assert_eq!(reopened.wave_reactions("s", 0).first().unwrap().1, "mid_skip");
    }

    #[test]
    fn test_db_schema_and_crud() {
        let dir = tempdir().unwrap();
        let db = MusicDb::open(dir.path(), "listener").unwrap();
        let t = Track {
            id: "dz:123".into(),
            source: "deezer".into(),
            deezer_id: 123,
            title: "Test Track".into(),
            artist: "Test Artist".into(),
            artist_id: 42,
            ..Default::default()
        };
        let saved = db.upsert_track(&t).unwrap();
        assert_eq!(saved.id, "dz:123");
        db.set_favorite("dz:123", true);
        assert_eq!(db.get_favorites().len(), 1);
        assert_eq!(db.local_artist_tracks(42)[0].id, "dz:123");
        assert!(db.local_artist_tracks(43).is_empty());
        let pl = db
            .create_playlist(None, "My Mix", "desc", "", &[t], &[])
            .unwrap();
        assert_eq!(pl.tracks.len(), 1);
        assert!(db.delete_playlist(&pl.id));
        assert!(!db.get_tombstones().is_empty());
    }
}
