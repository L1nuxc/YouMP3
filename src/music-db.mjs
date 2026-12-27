import { DatabaseSync } from 'node:sqlite';
import { mkdirSync } from 'node:fs';
import { randomUUID } from 'node:crypto';
import path from 'node:path';

function parseContributors(json) {
  if (!json) return [];
  try {
    const parsed = JSON.parse(json);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

function hydrateTrack(row) {
  if (!row) return null;
  return {
    id: row.id,
    source: row.source,
    deezer_id: Number(row.deezer_id || 0),
    title: row.title,
    artist: row.artist || '',
    artist_id: Number(row.artist_id || 0),
    contributors: parseContributors(row.contributors_json),
    album: row.album || '',
    album_id: Number(row.album_id || 0),
    duration_sec: Number(row.duration_sec || 0),
    cover_url: row.cover_url || '',
    isrc: row.isrc || '',
    is_explicit: Boolean(row.is_explicit),
    source_url: row.source_url || '',
    job_id: row.job_id || null,
    is_favorite: Boolean(row.is_favorite),
    cached: Boolean(row.is_cached),
    pinned_cache: Boolean(row.is_pinned_cache),
    added_at: Number(row.added_at || 0),
    ...(row.playlist_added_at != null ? { playlist_added_at: Number(row.playlist_added_at) } : {}),
    ...(row.disc_number != null ? { disc_number: Number(row.disc_number || 1) } : {}),
    ...(row.track_position != null ? { track_position: Number(row.track_position || 0) } : {}),
    last_played_at: row.last_played_at != null ? Number(row.last_played_at) : null,
    play_count: Number(row.play_count || 0),
  };
}

function normalizeTrackInput(track) {
  const id = String(track.id || (track.deezer_id ? 'dz:' + track.deezer_id : '')).trim();
  if (!id) throw new Error('Track id is required');
  const source = String(
    track.source ||
      (id.startsWith('dz:')
        ? 'deezer'
        : id.startsWith('yt:')
          ? 'youtube'
          : id.startsWith('sc:')
            ? 'soundcloud'
            : 'local'),
  );
  const contributors = Array.isArray(track.contributors)
    ? track.contributors
        .map((c) => ({ id: Number(c?.id || 0), name: String(c?.name || '').trim() }))
        .filter((c) => c.name)
    : [];
  return {
    id,
    source,
    deezer_id: Number(track.deezer_id || (id.startsWith('dz:') ? id.slice(3) : 0) || 0),
    title: String(track.title || ''),
    artist: String(track.artist || ''),
    artist_id: Number(track.artist_id || 0),
    contributors_json: JSON.stringify(contributors),
    album: String(track.album || ''),
    album_id: Number(track.album_id || 0),
    duration_sec: Number(track.duration_sec || 0),
    cover_url: String(track.cover_url || ''),
    isrc: String(track.isrc || ''),
    is_explicit: track.is_explicit ? 1 : 0,
    source_url: String(track.source_url || ''),
    job_id: track.job_id ? String(track.job_id) : null,
    is_favorite: track.is_favorite ? 1 : 0,
    added_at: Number(track.added_at || Date.now()),
  };
}

export function createMusicDb(downloadsDir, mode = 'listener') {
  mkdirSync(downloadsDir, { recursive: true });
  const dbPath = path.join(downloadsDir, mode === 'studio' ? 'music-studio.db' : 'music.db');
  const sqlite = new DatabaseSync(dbPath);

  sqlite.exec(`
    PRAGMA journal_mode = WAL;
    PRAGMA foreign_keys = ON;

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

    CREATE TABLE IF NOT EXISTS lyrics_offsets (
      track_id TEXT PRIMARY KEY,
      offset_ms INTEGER NOT NULL DEFAULT 0,
      updated_at INTEGER NOT NULL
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

    CREATE INDEX IF NOT EXISTS idx_tracks_fav ON tracks(is_favorite, added_at DESC);
    CREATE INDEX IF NOT EXISTS idx_play_history_at ON play_history(played_at DESC, id DESC);
    INSERT OR IGNORE INTO taste_artists (artist_id, name, picture_url, position, added_at)
      SELECT artist_id, name, picture_url, 0, followed_at FROM followed_artists;
    INSERT OR IGNORE INTO followed_artists (artist_id, name, picture_url, followed_at)
      SELECT artist_id, name, picture_url, added_at FROM taste_artists;
    CREATE INDEX IF NOT EXISTS idx_playlist_tracks_pos ON playlist_tracks(playlist_id, position ASC);
    CREATE INDEX IF NOT EXISTS idx_audio_cache_lru ON audio_cache(pinned, last_accessed_at ASC);
    CREATE INDEX IF NOT EXISTS idx_album_tracks_order ON album_tracks(album_id, disc_number ASC, track_position ASC);
  `);

  // Idempotent soft migrations for play_history behavioral columns
  const histCols = new Set(
    sqlite
      .prepare('PRAGMA table_info(play_history)')
      .all()
      .map((c) => c.name),
  );
  if (!histCols.has('duration_played_sec')) {
    sqlite.exec('ALTER TABLE play_history ADD COLUMN duration_played_sec REAL DEFAULT 0');
  }
  if (!histCols.has('track_duration_sec')) {
    sqlite.exec('ALTER TABLE play_history ADD COLUMN track_duration_sec REAL DEFAULT 0');
  }
  if (!histCols.has('completion_ratio')) {
    sqlite.exec('ALTER TABLE play_history ADD COLUMN completion_ratio REAL DEFAULT 0');
  }
  if (!histCols.has('outcome')) {
    sqlite.exec("ALTER TABLE play_history ADD COLUMN outcome TEXT DEFAULT 'started'");
  }
  if (!histCols.has('context')) {
    sqlite.exec("ALTER TABLE play_history ADD COLUMN context TEXT DEFAULT 'manual'");
  }

  const stmtUpsertTrack = sqlite.prepare(`
    INSERT INTO tracks (
      id, source, deezer_id, title, artist, artist_id, contributors_json,
      album, album_id, duration_sec, cover_url, isrc, is_explicit,
      source_url, job_id, is_favorite, added_at
    ) VALUES (
      ?, ?, ?, ?, ?, ?, ?,
      ?, ?, ?, ?, ?, ?,
      ?, ?, ?, ?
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
  `);

  const stmtGetTrack = sqlite.prepare(`
    SELECT t.*, CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached
    FROM tracks t
    LEFT JOIN audio_cache ac ON ac.track_id = t.id
    WHERE t.id = ?
  `);

  const stmtSetTrackJobId = sqlite.prepare(`UPDATE tracks SET job_id = ? WHERE id = ?`);
  const stmtSetFavorite = sqlite.prepare(`UPDATE tracks SET is_favorite = ? WHERE id = ?`);
  const stmtGetFavorites = sqlite.prepare(`
    SELECT t.*, CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached
    FROM tracks t
    LEFT JOIN audio_cache ac ON ac.track_id = t.id
    WHERE t.is_favorite = 1
    ORDER BY t.added_at DESC
  `);

  const stmtGetPlaylists = sqlite.prepare(`
    SELECT * FROM playlists ORDER BY updated_at DESC, created_at DESC
  `);
  const stmtGetPlaylistById = sqlite.prepare(`SELECT * FROM playlists WHERE id = ?`);
  const stmtGetPlaylistTracks = sqlite.prepare(`
    SELECT pt.playlist_id, pt.position, pt.added_at AS playlist_added_at, t.*,
           CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached
    FROM playlist_tracks pt
    JOIN tracks t ON t.id = pt.track_id
    LEFT JOIN audio_cache ac ON ac.track_id = t.id
    WHERE pt.playlist_id = ?
    ORDER BY pt.position ASC
  `);
  const stmtGetAllPlaylistTracks = sqlite.prepare(`
    SELECT pt.playlist_id, pt.position, pt.added_at AS playlist_added_at, t.*,
           CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached
    FROM playlist_tracks pt
    JOIN tracks t ON t.id = pt.track_id
    LEFT JOIN audio_cache ac ON ac.track_id = t.id
    ORDER BY pt.playlist_id ASC, pt.position ASC
  `);
  const stmtInsertPlaylist = sqlite.prepare(`
    INSERT INTO playlists (id, title, description, cover_url, created_at, updated_at)
    VALUES (?, ?, ?, ?, ?, ?)
  `);
  const stmtDeletePlaylist = sqlite.prepare(`DELETE FROM playlists WHERE id = ?`);
  const stmtMaxPlaylistPos = sqlite.prepare(`
    SELECT COALESCE(MAX(position), -1) AS max_pos FROM playlist_tracks WHERE playlist_id = ?
  `);
  const stmtInsertPlaylistTrack = sqlite.prepare(`
    INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position, added_at)
    VALUES (?, ?, ?, ?)
  `);
  const stmtDeletePlaylistTrack = sqlite.prepare(`
    DELETE FROM playlist_tracks WHERE playlist_id = ? AND track_id = ?
  `);
  const stmtTouchPlaylist = sqlite.prepare(`UPDATE playlists SET updated_at = ? WHERE id = ?`);

  const stmtGetFollowedArtists = sqlite.prepare(`
    SELECT * FROM followed_artists ORDER BY followed_at DESC
  `);
  const stmtUpsertFollowedArtist = sqlite.prepare(`
    INSERT INTO followed_artists (artist_id, name, picture_url, followed_at)
    VALUES (?, ?, ?, ?)
    ON CONFLICT(artist_id) DO UPDATE SET
      name = excluded.name,
      picture_url = CASE WHEN excluded.picture_url != '' THEN excluded.picture_url ELSE followed_artists.picture_url END
  `);
  const stmtDeleteFollowedArtist = sqlite.prepare(
    `DELETE FROM followed_artists WHERE artist_id = ?`,
  );

  const stmtGetSavedAlbums = sqlite.prepare(`
    SELECT * FROM saved_albums ORDER BY saved_at DESC
  `);
  const stmtGetSavedAlbumById = sqlite.prepare(`
    SELECT * FROM saved_albums WHERE album_id = ?
  `);
  const stmtGetAlbumTracksOrdered = sqlite.prepare(`
    SELECT at.disc_number, at.track_position, t.*,
           CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached,
           CASE WHEN ac.pinned = 1 THEN 1 ELSE 0 END AS is_pinned_cache
    FROM album_tracks at
    JOIN tracks t ON t.id = at.track_id
    LEFT JOIN audio_cache ac ON ac.track_id = t.id
    WHERE at.album_id = ?
    ORDER BY at.disc_number ASC, at.track_position ASC
  `);
  const stmtDeleteAlbumTracks = sqlite.prepare(`DELETE FROM album_tracks WHERE album_id = ?`);
  const stmtInsertAlbumTrack = sqlite.prepare(`
    INSERT INTO album_tracks (album_id, track_id, disc_number, track_position)
    VALUES (?, ?, ?, ?)
    ON CONFLICT(album_id, track_id) DO UPDATE SET
      disc_number = excluded.disc_number,
      track_position = excluded.track_position
  `);
  const stmtGetAlbumTracks = sqlite.prepare(`
    SELECT t.*,
           CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached,
           CASE WHEN ac.pinned = 1 THEN 1 ELSE 0 END AS is_pinned_cache
    FROM tracks t
    LEFT JOIN audio_cache ac ON ac.track_id = t.id
    WHERE t.album_id = ?
    ORDER BY t.added_at ASC, t.rowid ASC
  `);
  const stmtUpsertSavedAlbum = sqlite.prepare(`
    INSERT INTO saved_albums (album_id, title, artist, artist_id, cover_url, release_date, saved_at)
    VALUES (?, ?, ?, ?, ?, ?, ?)
    ON CONFLICT(album_id) DO UPDATE SET
      title = excluded.title,
      artist = CASE WHEN excluded.artist != '' THEN excluded.artist ELSE saved_albums.artist END,
      artist_id = CASE WHEN excluded.artist_id > 0 THEN excluded.artist_id ELSE saved_albums.artist_id END,
      cover_url = CASE WHEN excluded.cover_url != '' THEN excluded.cover_url ELSE saved_albums.cover_url END,
      release_date = CASE WHEN excluded.release_date != '' THEN excluded.release_date ELSE saved_albums.release_date END
  `);
  const stmtDeleteSavedAlbum = sqlite.prepare(`DELETE FROM saved_albums WHERE album_id = ?`);

  const stmtRecordTrackPlay = sqlite.prepare(`
    UPDATE tracks SET last_played_at = ?, play_count = play_count + 1 WHERE id = ?
  `);
  const stmtInsertPlayHistory = sqlite.prepare(`
    INSERT INTO play_history (track_id, played_at, duration_played_sec, track_duration_sec, completion_ratio, outcome)
    VALUES (?, ?, ?, ?, ?, ?)
  `);
  const stmtGetHistory = sqlite.prepare(`
    SELECT ph.id AS history_id, ph.played_at,
           ph.duration_played_sec, ph.track_duration_sec, ph.completion_ratio, ph.outcome, t.*,
           CASE WHEN ac.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_cached
    FROM play_history ph
    JOIN tracks t ON t.id = ph.track_id
    LEFT JOIN audio_cache ac ON ac.track_id = t.id
    ORDER BY ph.played_at DESC, ph.id DESC
    LIMIT ?
  `);
  const stmtGetDislikes = sqlite.prepare(`SELECT * FROM disliked_items ORDER BY created_at DESC`);
  const stmtUpsertDislike = sqlite.prepare(`
    INSERT INTO disliked_items (item_key, kind, track_id, artist_id, title, artist, created_at)
    VALUES (?, ?, ?, ?, ?, ?, ?)
    ON CONFLICT(item_key) DO UPDATE SET
      title = CASE WHEN excluded.title != '' THEN excluded.title ELSE disliked_items.title END,
      artist = CASE WHEN excluded.artist != '' THEN excluded.artist ELSE disliked_items.artist END,
      created_at = excluded.created_at
  `);
  const stmtDeleteDislike = sqlite.prepare(`DELETE FROM disliked_items WHERE item_key = ?`);
  const stmtRecordTombstone = sqlite.prepare(`
    INSERT INTO sync_tombstones (entity_key, collection, doc_id, deleted_at)
    VALUES (?, ?, ?, ?)
    ON CONFLICT(entity_key) DO UPDATE SET deleted_at = excluded.deleted_at
  `);
  const stmtClearTombstone = sqlite.prepare(`DELETE FROM sync_tombstones WHERE entity_key = ?`);
  const stmtClearHistory = sqlite.prepare(`DELETE FROM play_history`);

  const stmtRecordSearch = sqlite.prepare(`
    INSERT INTO search_history (query, updated_at) VALUES (?, ?)
    ON CONFLICT(query) DO UPDATE SET updated_at = excluded.updated_at
  `);
  const stmtGetSearchHistory = sqlite.prepare(`
    SELECT query, updated_at FROM search_history ORDER BY updated_at DESC LIMIT ?
  `);
  const stmtRemoveSearchHistory = sqlite.prepare(`DELETE FROM search_history WHERE query = ?`);
  const stmtClearSearchHistory = sqlite.prepare(`DELETE FROM search_history`);

  const stmtGetMapping = sqlite.prepare(`SELECT * FROM source_mappings WHERE track_id = ?`);
  const stmtSaveMapping = sqlite.prepare(`
    INSERT INTO source_mappings (
      track_id, provider, video_id, page_url, stream_url, content_type,
      byte_len, duration_sec, score, pinned, expires_at, updated_at
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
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
  `);
  const stmtDeleteMapping = sqlite.prepare(`DELETE FROM source_mappings WHERE track_id = ?`);

  const stmtGetAudioCache = sqlite.prepare(`SELECT * FROM audio_cache WHERE track_id = ?`);
  const stmtTouchAudioCache = sqlite.prepare(
    `UPDATE audio_cache SET last_accessed_at = ? WHERE track_id = ?`,
  );
  const stmtSaveAudioCache = sqlite.prepare(`
    INSERT INTO audio_cache (
      track_id, file_name, content_type, byte_len, duration_sec, last_accessed_at, pinned
    ) VALUES (?, ?, ?, ?, ?, ?, ?)
    ON CONFLICT(track_id) DO UPDATE SET
      file_name = excluded.file_name,
      content_type = excluded.content_type,
      byte_len = excluded.byte_len,
      duration_sec = excluded.duration_sec,
      last_accessed_at = excluded.last_accessed_at,
      pinned = excluded.pinned
  `);
  const stmtDeleteAudioCache = sqlite.prepare(`DELETE FROM audio_cache WHERE track_id = ?`);
  const stmtListAudioCacheLRU = sqlite.prepare(`
    SELECT * FROM audio_cache WHERE pinned = 0 ORDER BY last_accessed_at ASC
  `);
  const stmtAudioCacheStats = sqlite.prepare(`
    SELECT COUNT(*) AS count, COALESCE(SUM(byte_len), 0) AS bytes FROM audio_cache
  `);
  const stmtGetCachedTrackIds = sqlite.prepare(`SELECT track_id FROM audio_cache`);
  const stmtGetPinnedCachedTrackIds = sqlite.prepare(
    `SELECT track_id FROM audio_cache WHERE pinned = 1`,
  );

  const stmtGetLyrics = sqlite.prepare(`SELECT * FROM lyrics_cache WHERE track_id = ?`);
  const stmtSaveLyrics = sqlite.prepare(`
    INSERT INTO lyrics_cache (
      track_id, synced_lrc, plain_lyrics, instrumental, status, offset_ms, source, updated_at
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
    ON CONFLICT(track_id) DO UPDATE SET
      synced_lrc = excluded.synced_lrc,
      plain_lyrics = excluded.plain_lyrics,
      instrumental = excluded.instrumental,
      status = excluded.status,
      offset_ms = excluded.offset_ms,
      source = excluded.source,
      updated_at = excluded.updated_at
  `);
  const stmtUpdateLyricsOffset = sqlite.prepare(`
    UPDATE lyrics_cache SET offset_ms = ?, updated_at = ? WHERE track_id = ?
  `);
  const stmtGetLyricsOffset = sqlite.prepare(`
    SELECT track_id, offset_ms, updated_at FROM lyrics_offsets WHERE track_id = ?
  `);
  const stmtGetAllLyricsOffsets = sqlite.prepare(`
    SELECT track_id, offset_ms, updated_at FROM lyrics_offsets
  `);
  const stmtUpsertLyricsOffset = sqlite.prepare(`
    INSERT INTO lyrics_offsets (track_id, offset_ms, updated_at)
    VALUES (?, ?, ?)
    ON CONFLICT(track_id) DO UPDATE SET
      offset_ms = excluded.offset_ms,
      updated_at = excluded.updated_at
  `);

  function runTransaction(fn) {
    sqlite.exec('BEGIN IMMEDIATE');
    try {
      const result = fn();
      sqlite.exec('COMMIT');
      return result;
    } catch (err) {
      try {
        sqlite.exec('ROLLBACK');
      } catch {}
      throw err;
    }
  }

  function runUpsertTrack(track) {
    const n = normalizeTrackInput(track);
    stmtUpsertTrack.run(
      n.id,
      n.source,
      n.deezer_id,
      n.title,
      n.artist,
      n.artist_id,
      n.contributors_json,
      n.album,
      n.album_id,
      n.duration_sec,
      n.cover_url,
      n.isrc,
      n.is_explicit,
      n.source_url,
      n.job_id,
      n.is_favorite,
      n.added_at,
    );
    return n.id;
  }

  const listSaved = sqlite.prepare(
    'SELECT t.* FROM saved_tracks s JOIN tracks t ON t.id=s.track_id ORDER BY s.saved_at DESC',
  );
  const saveTrack = sqlite.prepare(
    'INSERT OR IGNORE INTO saved_tracks(track_id,saved_at) VALUES (?,?)',
  );
  const removeSaved = sqlite.prepare('DELETE FROM saved_tracks WHERE track_id=?');
  function setSavedTrack(track, saved) {
    if (saved) runTransaction(() => saveTrack.run(runUpsertTrack(track), Date.now()));
    else removeSaved.run(track.id);
  }

  function getTrack(id) {
    return hydrateTrack(stmtGetTrack.get(String(id)));
  }

  function upsertTrack(track) {
    const id = runUpsertTrack(track);
    return getTrack(id);
  }

  function upsertTracks(tracks) {
    if (!Array.isArray(tracks) || !tracks.length) return [];
    const ids = runTransaction(() => tracks.map((t) => runUpsertTrack(t)));
    return ids.map((id) => getTrack(id)).filter(Boolean);
  }

  function setTrackJobId(trackId, jobId) {
    stmtSetTrackJobId.run(jobId ? String(jobId) : null, String(trackId));
    return getTrack(trackId);
  }

  function setFavorite(trackId, fav) {
    let id = trackId;
    if (trackId && typeof trackId === 'object') {
      id = runUpsertTrack(trackId);
    }
    const sid = String(id);
    stmtSetFavorite.run(fav ? 1 : 0, sid);
    if (fav) stmtClearTombstone.run(`favorites:${sid}`);
    else stmtRecordTombstone.run(`favorites:${sid}`, 'favorites', sid, Date.now());
    return getTrack(sid);
  }

  function getFavorites() {
    return stmtGetFavorites.all().map(hydrateTrack);
  }

  function hydratePlaylist(row, trackRows) {
    return {
      id: row.id,
      title: row.title,
      description: row.description || '',
      cover_url: row.cover_url || '',
      created_at: Number(row.created_at),
      updated_at: Number(row.updated_at),
      tracks: trackRows.map(hydrateTrack),
    };
  }

  function getPlaylist(id) {
    const row = stmtGetPlaylistById.get(String(id));
    if (!row) return null;
    return hydratePlaylist(row, stmtGetPlaylistTracks.all(row.id));
  }

  function getPlaylists() {
    const rows = stmtGetPlaylists.all();
    const byPlaylist = new Map();
    for (const tr of stmtGetAllPlaylistTracks.all()) {
      let arr = byPlaylist.get(tr.playlist_id);
      if (!arr) {
        arr = [];
        byPlaylist.set(tr.playlist_id, arr);
      }
      arr.push(tr);
    }
    return rows.map((row) => hydratePlaylist(row, byPlaylist.get(row.id) || []));
  }

  function createPlaylist({
    id: requestedId = '',
    title,
    description = '',
    cover_url = '',
    trackIds = [],
    tracks = [],
  } = {}) {
    const cleanTitle = String(title || '').trim();
    if (!cleanTitle) throw new Error('Playlist title is required');
    const id =
      requestedId && /^[a-zA-Z0-9_-]{1,120}$/.test(String(requestedId))
        ? String(requestedId)
        : randomUUID();
    const now = Date.now();
    runTransaction(() => {
      stmtInsertPlaylist.run(
        id,
        cleanTitle,
        String(description || ''),
        String(cover_url || ''),
        now,
        now,
      );
      stmtClearTombstone.run(`playlists:${id}`);
      const orderedIds = [];
      const seen = new Set();
      if (Array.isArray(tracks)) {
        for (const t of tracks) {
          if (!t) continue;
          const tid = typeof t === 'string' ? t : runUpsertTrack(t);
          if (!seen.has(tid)) {
            seen.add(tid);
            orderedIds.push(tid);
          }
        }
      }
      if (Array.isArray(trackIds)) {
        for (const tid of trackIds) {
          const s = String(tid || '').trim();
          if (s && !seen.has(s)) {
            seen.add(s);
            orderedIds.push(s);
          }
        }
      }
      orderedIds.forEach((tid, index) => {
        stmtInsertPlaylistTrack.run(id, tid, index, now);
      });
    });
    return getPlaylist(id);
  }

  function updatePlaylist(id, patch = {}) {
    const existing = stmtGetPlaylistById.get(String(id));
    if (!existing) return null;
    const title =
      patch.title !== undefined
        ? String(patch.title || '').trim() || existing.title
        : existing.title;
    const description =
      patch.description !== undefined ? String(patch.description || '') : existing.description;
    const coverUrl =
      patch.cover_url !== undefined ? String(patch.cover_url || '') : existing.cover_url;
    const now = Date.now();
    sqlite
      .prepare(
        `UPDATE playlists SET title = ?, description = ?, cover_url = ?, updated_at = ? WHERE id = ?`,
      )
      .run(title, description, coverUrl, now, String(id));
    return getPlaylist(id);
  }

  function deletePlaylist(id) {
    const pid = String(id);
    const info = stmtDeletePlaylist.run(pid);
    if (info.changes > 0) stmtRecordTombstone.run(`playlists:${pid}`, 'playlists', pid, Date.now());
    return info.changes > 0;
  }

  function addTrackToPlaylist(playlistId, track) {
    const existing = stmtGetPlaylistById.get(String(playlistId));
    if (!existing) return null;
    const now = Date.now();
    runTransaction(() => {
      const trackId = typeof track === 'string' ? String(track) : runUpsertTrack(track);
      const { max_pos } = stmtMaxPlaylistPos.get(String(playlistId));
      stmtInsertPlaylistTrack.run(String(playlistId), trackId, Number(max_pos) + 1, now);
      stmtTouchPlaylist.run(now, String(playlistId));
    });
    return getPlaylist(playlistId);
  }

  function movePlaylistTrack(playlistId, trackId, targetId) {
    if (!stmtGetPlaylistById.get(playlistId)) return null;
    const ids = sqlite
      .prepare('SELECT track_id FROM playlist_tracks WHERE playlist_id=? ORDER BY position')
      .all(playlistId)
      .map((row) => row.track_id);
    const from = ids.indexOf(trackId);
    const to = ids.indexOf(targetId);
    if (from < 0 || to < 0) return null;
    if (from !== to) {
      ids.splice(from, 1);
      ids.splice(to, 0, trackId);
      const change = sqlite.prepare(
        'UPDATE playlist_tracks SET position=? WHERE playlist_id=? AND track_id=?',
      );
      runTransaction(() => {
        ids.forEach((id, index) => change.run(index, playlistId, id));
        stmtTouchPlaylist.run(Date.now(), playlistId);
      });
    }
    return getPlaylist(playlistId);
  }

  function reorderPlaylistTracks(playlistId, orderedIds) {
    const pid = String(playlistId);
    if (!stmtGetPlaylistById.get(pid) || !Array.isArray(orderedIds)) return null;
    const currentIds = sqlite
      .prepare('SELECT track_id FROM playlist_tracks WHERE playlist_id=? ORDER BY position')
      .all(pid)
      .map((row) => row.track_id);
    const currentSet = new Set(currentIds);
    const nextIds = [];
    const seen = new Set();
    for (const rawId of orderedIds) {
      const id = String(rawId || '');
      if (currentSet.has(id) && !seen.has(id)) {
        seen.add(id);
        nextIds.push(id);
      }
    }
    for (const id of currentIds) {
      if (!seen.has(id)) nextIds.push(id);
    }
    const change = sqlite.prepare(
      'UPDATE playlist_tracks SET position=? WHERE playlist_id=? AND track_id=?',
    );
    runTransaction(() => {
      nextIds.forEach((id, index) => change.run(index, pid, id));
      stmtTouchPlaylist.run(Date.now(), pid);
    });
    return getPlaylist(pid);
  }

  function duplicatePlaylist(playlistId) {
    const source = getPlaylist(playlistId);
    if (!source) return null;
    return createPlaylist({
      title: `${source.title} (копия)`,
      description: source.description || '',
      cover_url: source.cover_url || '',
      trackIds: (source.tracks || []).map((t) => t.id),
    });
  }

  function removeTrackFromPlaylist(playlistId, trackId) {
    const existing = stmtGetPlaylistById.get(String(playlistId));
    if (!existing) return null;
    const info = stmtDeletePlaylistTrack.run(String(playlistId), String(trackId));
    if (info.changes > 0) stmtTouchPlaylist.run(Date.now(), String(playlistId));
    return getPlaylist(playlistId);
  }

  function getFollowedArtists() {
    return stmtGetFollowedArtists.all().map((r) => ({
      artist_id: Number(r.artist_id),
      name: r.name,
      picture_url: r.picture_url || '',
      followed_at: Number(r.followed_at),
    }));
  }

  function followArtist(artist) {
    const artistId = Number(artist?.artist_id ?? artist?.id ?? 0);
    if (!artistId) throw new Error('artist_id is required');
    const name = String(artist?.name || '').trim() || `Artist #${artistId}`;
    const pictureUrl = String(
      artist?.picture_url || artist?.picture_xl || artist?.picture_big || artist?.picture || '',
    );
    const now = Number(artist?.followed_at || Date.now());
    stmtUpsertFollowedArtist.run(artistId, name, pictureUrl, now);
    sqlite
      .prepare(
        `INSERT INTO taste_artists (artist_id, name, picture_url, position, added_at)
         VALUES (?, ?, ?, (SELECT COALESCE(MAX(position) + 1, 0) FROM taste_artists), ?)
         ON CONFLICT(artist_id) DO UPDATE SET
           name = excluded.name,
           picture_url = CASE WHEN excluded.picture_url != '' THEN excluded.picture_url ELSE taste_artists.picture_url END`,
      )
      .run(artistId, name, pictureUrl, now);
    stmtClearTombstone.run(`followedArtists:${artistId}`);
    return { artist_id: artistId, name, picture_url: pictureUrl, followed_at: now };
  }

  function unfollowArtist(artistId) {
    const aid = Number(artistId);
    const info = stmtDeleteFollowedArtist.run(aid);
    sqlite.prepare('DELETE FROM taste_artists WHERE artist_id = ?').run(aid);
    if (info.changes > 0) {
      stmtRecordTombstone.run(`followedArtists:${aid}`, 'followedArtists', String(aid), Date.now());
    }
    return info.changes > 0;
  }

  function getSavedAlbums() {
    return stmtGetSavedAlbums.all().map((r) => ({
      album_id: Number(r.album_id),
      title: r.title,
      artist: r.artist || '',
      artist_id: Number(r.artist_id || 0),
      cover_url: r.cover_url || '',
      release_date: r.release_date || '',
      saved_at: Number(r.saved_at),
    }));
  }

  function saveAlbum(album) {
    const albumId = Number(album?.album_id ?? album?.id ?? 0);
    if (!albumId) throw new Error('album_id is required');
    const title = String(album?.title || '').trim() || `Album #${albumId}`;
    const artist = String(album?.artist?.name ?? album?.artist ?? '');
    const artistId = Number(album?.artist_id ?? album?.artist?.id ?? 0);
    const coverUrl = String(
      album?.cover_url || album?.cover_xl || album?.cover_big || album?.cover_medium || '',
    );
    const releaseDate = String(album?.release_date || '');
    const now = Number(album?.saved_at || Date.now());
    stmtUpsertSavedAlbum.run(albumId, title, artist, artistId, coverUrl, releaseDate, now);
    stmtClearTombstone.run(`savedAlbums:${albumId}`);
    return {
      album_id: albumId,
      title,
      artist,
      artist_id: artistId,
      cover_url: coverUrl,
      release_date: releaseDate,
      saved_at: now,
    };
  }

  function getSavedAlbum(albumId) {
    const r = stmtGetSavedAlbumById.get(Number(albumId));
    if (!r) return null;
    return {
      album_id: Number(r.album_id),
      id: Number(r.album_id),
      title: r.title,
      artist: r.artist || '',
      artist_id: Number(r.artist_id || 0),
      cover_url: r.cover_url || '',
      release_date: r.release_date || '',
      saved_at: Number(r.saved_at),
    };
  }

  function setAlbumTracks(albumId, tracks = []) {
    const aid = Number(albumId);
    if (!aid || !Array.isArray(tracks)) return [];
    const savedAlbum = stmtGetSavedAlbumById.get(aid);
    if (!savedAlbum) return [];
    runTransaction(() => {
      stmtDeleteAlbumTracks.run(aid);
      tracks.forEach((t, idx) => {
        if (!t || !(t.id || t.deezer_id)) return;
        const tid = runUpsertTrack({
          ...t,
          album_id: Number(t.album_id || aid),
          album: t.album || savedAlbum.title,
          cover_url: t.cover_url || savedAlbum.cover_url,
        });
        const disc = Math.max(1, Number(t.disc_number ?? t.disk_number ?? 1) || 1);
        const pos = Math.max(1, Number(t.track_position ?? idx + 1) || idx + 1);
        stmtInsertAlbumTrack.run(aid, tid, disc, pos);
      });
    });
    return getAlbumTracks(aid);
  }

  function getAlbumTracks(albumId) {
    const aid = Number(albumId);
    const ordered = stmtGetAlbumTracksOrdered.all(aid);
    if (ordered.length) return ordered.map(hydrateTrack);
    return stmtGetAlbumTracks.all(aid).map(hydrateTrack);
  }

  function unsaveAlbum(albumId) {
    const aid = Number(albumId);
    const info = stmtDeleteSavedAlbum.run(aid);
    if (info.changes > 0) {
      stmtRecordTombstone.run(`savedAlbums:${aid}`, 'savedAlbums', String(aid), Date.now());
    }
    return info.changes > 0;
  }

  function recordPlay(track, meta = {}) {
    const now = Date.now();
    const durationPlayed = Math.max(0, Number(meta.durationPlayedSec || 0));
    const trackDuration = Math.max(0, Number(meta.trackDurationSec || track?.duration_sec || 0));
    const ratio =
      meta.completionRatio != null
        ? Math.max(0, Math.min(1, Number(meta.completionRatio) || 0))
        : trackDuration > 0
          ? Math.max(0, Math.min(1, durationPlayed / trackDuration))
          : 0;
    const allowedOutcomes = new Set(['started', 'early_skip', 'mid_skip', 'played', 'completed']);
    const outcome = allowedOutcomes.has(meta.outcome) ? meta.outcome : 'started';

    const id = runTransaction(() => {
      const tid = typeof track === 'string' ? String(track) : runUpsertTrack(track);
      stmtRecordTrackPlay.run(now, tid);
      stmtInsertPlayHistory.run(tid, now, durationPlayed, trackDuration, ratio, outcome);
      return tid;
    });
    return getTrack(id);
  }

  function recordPlayOutcome(track, meta = {}) {
    const now = Date.now();
    const tid = typeof track === 'string' ? String(track) : track?.id ? runUpsertTrack(track) : '';
    if (!tid) return null;
    const durationPlayed = Math.max(0, Number(meta.durationPlayedSec || 0));
    const trackDuration = Math.max(0, Number(meta.trackDurationSec || track?.duration_sec || 0));
    const ratio =
      meta.completionRatio != null
        ? Math.max(0, Math.min(1, Number(meta.completionRatio) || 0))
        : trackDuration > 0
          ? Math.max(0, Math.min(1, durationPlayed / trackDuration))
          : 0;
    const allowedOutcomes = new Set(['started', 'early_skip', 'mid_skip', 'played', 'completed']);
    const outcome = allowedOutcomes.has(meta.outcome) ? meta.outcome : 'started';

    // Update the newest history entry for this track if it was started recently (< 30 min), else insert.
    const latest = sqlite
      .prepare(
        'SELECT id, played_at, outcome FROM play_history WHERE track_id = ? ORDER BY id DESC LIMIT 1',
      )
      .get(tid);
    if (latest && now - Number(latest.played_at) < 30 * 60 * 1000 && latest.outcome === 'started') {
      sqlite
        .prepare(
          'UPDATE play_history SET duration_played_sec = ?, track_duration_sec = ?, completion_ratio = ?, outcome = ? WHERE id = ?',
        )
        .run(durationPlayed, trackDuration, ratio, outcome, latest.id);
      return getTrack(tid);
    }
    stmtInsertPlayHistory.run(tid, now, durationPlayed, trackDuration, ratio, outcome);
    return getTrack(tid);
  }

  function getHistory(limit = 50) {
    const safeLimit = Math.max(1, Math.min(500, Number(limit) || 50));
    return stmtGetHistory.all(safeLimit).map((row) => ({
      ...hydrateTrack(row),
      history_id: Number(row.history_id),
      played_at: Number(row.played_at),
      duration_played_sec: Number(row.duration_played_sec || 0),
      track_duration_sec: Number(row.track_duration_sec || 0),
      completion_ratio: Number(row.completion_ratio || 0),
      outcome: String(row.outcome || 'started'),
    }));
  }

  function getDislikes() {
    return stmtGetDislikes.all().map((r) => ({
      item_key: r.item_key,
      kind: r.kind,
      track_id: r.track_id || '',
      artist_id: Number(r.artist_id || 0),
      title: r.title || '',
      artist: r.artist || '',
      created_at: Number(r.created_at),
    }));
  }

  function dislikeTrack(track) {
    const id = String(track?.id || '').trim();
    if (!id) throw new Error('Track id is required');
    const key = `track:${id}`;
    const now = Date.now();
    stmtUpsertDislike.run(
      key,
      'track',
      id,
      Number(track?.artist_id || 0),
      String(track?.title || ''),
      String(track?.artist || ''),
      now,
    );
    stmtClearTombstone.run(`dislikes:${key}`);
    return { item_key: key, kind: 'track', track_id: id, created_at: now };
  }

  function dislikeArtist(artist) {
    const aid = Number(artist?.artist_id ?? artist?.id ?? 0);
    if (!aid) throw new Error('artist_id is required');
    const key = `artist:${aid}`;
    const now = Date.now();
    stmtUpsertDislike.run(
      key,
      'artist',
      '',
      aid,
      '',
      String(artist?.name || artist?.artist || `Artist #${aid}`),
      now,
    );
    stmtClearTombstone.run(`dislikes:${key}`);
    return { item_key: key, kind: 'artist', artist_id: aid, created_at: now };
  }

  function removeDislike(itemKey) {
    const key = String(itemKey || '').trim();
    const info = stmtDeleteDislike.run(key);
    if (info.changes > 0) stmtRecordTombstone.run(`dislikes:${key}`, 'dislikes', key, Date.now());
    return info.changes > 0;
  }

  function recordTombstone(collection, docId, deletedAt = Date.now()) {
    const key = `${collection}:${docId}`;
    stmtRecordTombstone.run(key, String(collection), String(docId), Number(deletedAt));
  }

  function clearTombstone(collection, docId) {
    stmtClearTombstone.run(`${collection}:${docId}`);
  }

  function getTombstones() {
    return sqlite
      .prepare('SELECT entity_key, collection, doc_id, deleted_at FROM sync_tombstones')
      .all()
      .map((r) => ({
        entity_key: r.entity_key,
        collection: r.collection,
        doc_id: r.doc_id,
        deleted_at: Number(r.deleted_at),
      }));
  }

  function getSyncMeta(key) {
    const row = sqlite.prepare('SELECT value FROM sync_meta WHERE key = ?').get(String(key));
    return row ? row.value : null;
  }

  function setSyncMeta(key, value) {
    sqlite
      .prepare(
        'INSERT INTO sync_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value',
      )
      .run(String(key), String(value));
  }

  function clearHistory() {
    runTransaction(() => {
      stmtClearHistory.run();
      sqlite.exec(
        'UPDATE tracks SET last_played_at=NULL, play_count=0 WHERE last_played_at IS NOT NULL OR play_count<>0',
      );
    });
  }

  function recordSearch(query) {
    const q = String(query || '').trim();
    if (!q) return;
    stmtRecordSearch.run(q, Date.now());
  }

  function getSearchHistory(limit = 15) {
    const safeLimit = Math.max(1, Math.min(100, Number(limit) || 15));
    return stmtGetSearchHistory.all(safeLimit).map((r) => ({
      query: r.query,
      updated_at: Number(r.updated_at),
    }));
  }

  function removeSearchHistory(query) {
    const info = stmtRemoveSearchHistory.run(String(query || '').trim());
    return info.changes > 0;
  }

  function clearSearchHistory() {
    stmtClearSearchHistory.run();
  }

  function hydrateMapping(row) {
    if (!row) return null;
    return {
      track_id: row.track_id,
      provider: row.provider,
      video_id: row.video_id || '',
      page_url: row.page_url,
      stream_url: row.stream_url || '',
      content_type: row.content_type || '',
      byte_len: Number(row.byte_len || 0),
      duration_sec: Number(row.duration_sec || 0),
      score: Number(row.score || 0),
      pinned: Boolean(row.pinned),
      expires_at: Number(row.expires_at || 0),
      updated_at: Number(row.updated_at || 0),
    };
  }

  function getMapping(trackId) {
    return hydrateMapping(stmtGetMapping.get(String(trackId)));
  }

  function saveMapping(mapping) {
    const now = Date.now();
    stmtSaveMapping.run(
      String(mapping.track_id),
      String(mapping.provider || 'youtube'),
      String(mapping.video_id || ''),
      String(mapping.page_url || ''),
      String(mapping.stream_url || ''),
      String(mapping.content_type || ''),
      Number(mapping.byte_len || 0),
      Number(mapping.duration_sec || 0),
      Math.round(Number(mapping.score || 0)),
      mapping.pinned ? 1 : 0,
      Number(mapping.expires_at || 0),
      Number(mapping.updated_at || now),
    );
    return getMapping(mapping.track_id);
  }

  function deleteMapping(trackId) {
    const info = stmtDeleteMapping.run(String(trackId));
    return info.changes > 0;
  }

  function hydrateAudioCache(row) {
    if (!row) return null;
    return {
      track_id: row.track_id,
      file_name: row.file_name,
      content_type: row.content_type,
      byte_len: Number(row.byte_len || 0),
      duration_sec: Number(row.duration_sec || 0),
      last_accessed_at: Number(row.last_accessed_at || 0),
      pinned: Boolean(row.pinned),
    };
  }

  function getAudioCache(trackId) {
    return hydrateAudioCache(stmtGetAudioCache.get(String(trackId)));
  }

  function touchAudioCache(trackId) {
    stmtTouchAudioCache.run(Date.now(), String(trackId));
  }

  function saveAudioCache(entry) {
    const now = Date.now();
    stmtSaveAudioCache.run(
      String(entry.track_id),
      String(entry.file_name),
      String(entry.content_type || 'audio/mp4'),
      Number(entry.byte_len || 0),
      Number(entry.duration_sec || 0),
      Number(entry.last_accessed_at || now),
      entry.pinned ? 1 : 0,
    );
    return getAudioCache(entry.track_id);
  }

  function deleteAudioCache(trackId) {
    const info = stmtDeleteAudioCache.run(String(trackId));
    return info.changes > 0;
  }

  function listAudioCacheLRU() {
    return stmtListAudioCacheLRU.all().map(hydrateAudioCache);
  }

  function audioCacheStats() {
    const row = stmtAudioCacheStats.get();
    return { count: Number(row?.count || 0), bytes: Number(row?.bytes || 0) };
  }

  function getCachedTrackIds() {
    return stmtGetCachedTrackIds.all().map((r) => r.track_id);
  }

  function getPinnedCachedTrackIds() {
    return stmtGetPinnedCachedTrackIds.all().map((r) => r.track_id);
  }

  function hydrateLyrics(row) {
    if (!row) return null;
    return {
      track_id: row.track_id,
      synced_lrc: row.synced_lrc ?? null,
      plain_lyrics: row.plain_lyrics ?? null,
      instrumental: Boolean(row.instrumental),
      status: row.status,
      offset_ms: Number(row.offset_ms || 0),
      source: row.source || 'lrclib',
      updated_at: Number(row.updated_at || 0),
    };
  }

  function getLyricsOffset(trackId) {
    const row = stmtGetLyricsOffset.get(String(trackId));
    if (!row) return null;
    return {
      track_id: row.track_id,
      offset_ms: Number(row.offset_ms || 0),
      updated_at: Number(row.updated_at || 0),
    };
  }

  function getAllLyricsOffsets() {
    return stmtGetAllLyricsOffsets.all().map((row) => ({
      track_id: row.track_id,
      offset_ms: Number(row.offset_ms || 0),
      updated_at: Number(row.updated_at || 0),
    }));
  }

  function setLyricsOffset(trackId, offsetMs, updatedAt = Date.now()) {
    const id = String(trackId);
    const rounded = Math.max(-60000, Math.min(60000, Math.round(Number(offsetMs || 0))));
    const ts = Number(updatedAt || Date.now());
    stmtUpsertLyricsOffset.run(id, rounded, ts);
    stmtUpdateLyricsOffset.run(rounded, ts, id);
    return { track_id: id, offset_ms: rounded, updated_at: ts };
  }

  function getLyrics(trackId) {
    const hydrated = hydrateLyrics(stmtGetLyrics.get(String(trackId)));
    const savedOffset = getLyricsOffset(trackId);
    if (!hydrated) return null;
    if (savedOffset) hydrated.offset_ms = savedOffset.offset_ms;
    return hydrated;
  }

  function saveLyrics(entry) {
    const now = Date.now();
    const savedOffset = getLyricsOffset(entry.track_id);
    const offset = savedOffset ? savedOffset.offset_ms : Math.round(Number(entry.offset_ms || 0));
    stmtSaveLyrics.run(
      String(entry.track_id),
      entry.synced_lrc ?? null,
      entry.plain_lyrics ?? null,
      entry.instrumental ? 1 : 0,
      String(entry.status || 'not_found'),
      offset,
      String(entry.source || 'lrclib'),
      Number(entry.updated_at || now),
    );
    return getLyrics(entry.track_id);
  }

  function updateLyricsOffset(trackId, offsetMs) {
    const saved = setLyricsOffset(trackId, offsetMs, Date.now());
    return (
      getLyrics(trackId) || {
        track_id: saved.track_id,
        synced_lrc: null,
        plain_lyrics: null,
        instrumental: false,
        status: 'not_found',
        offset_ms: saved.offset_ms,
        source: 'lrclib',
        updated_at: saved.updated_at,
      }
    );
  }

  // Insert missing items. Never replace a newer local playlist or its ordering.
  function mergeCollections(data, available) {
    return runTransaction(() => {
      let count = 0;
      const imported = new Set();
      const favorites = new Set(data.favorites);
      for (const track of data.tracks) {
        const local = track.source === 'local';
        if (local && !available(track.id)) continue;
        const existing = getTrack(track.id);
        const jobId = local
          ? track.id
          : track.job_id && available(track.job_id)
            ? track.job_id
            : null;
        if (!existing) runUpsertTrack({ ...track, job_id: jobId, is_favorite: false });
        else if (jobId && !existing.job_id) setTrackJobId(track.id, jobId);
        if (favorites.has(track.id) && !existing?.is_favorite) {
          stmtSetFavorite.run(1, track.id);
          count++;
        }
        imported.add(track.id);
      }
      const now = Date.now();
      data.saved.forEach((id, i) => {
        if (imported.has(id)) count += Number(saveTrack.run(id, now - i).changes);
      });
      const hasPlaylist = sqlite.prepare('SELECT 1 FROM playlists WHERE id=?');
      for (const p of data.playlists) {
        if (hasPlaylist.get(p.id)) continue;
        stmtInsertPlaylist.run(
          p.id,
          p.title,
          p.description,
          p.cover_url,
          p.created_at,
          p.updated_at,
        );
        p.ids
          .filter((id) => imported.has(id))
          .forEach((id, index) => stmtInsertPlaylistTrack.run(p.id, id, index, p.updated_at));
        count++;
      }
      const artist = sqlite.prepare(
        'INSERT OR IGNORE INTO followed_artists(artist_id,name,picture_url,followed_at) VALUES (?,?,?,?)',
      );
      const album = sqlite.prepare(
        'INSERT OR IGNORE INTO saved_albums(album_id,title,artist,artist_id,cover_url,release_date,saved_at) VALUES (?,?,?,?,?,?,?)',
      );
      for (const a of data.artists)
        count += Number(artist.run(a.artist_id, a.name, a.picture_url, a.followed_at).changes);
      for (const a of data.albums) {
        count += Number(
          album.run(
            a.album_id,
            a.title,
            a.artist,
            a.artist_id,
            a.cover_url,
            a.release_date,
            a.saved_at,
          ).changes,
        );
        if (Array.isArray(a.tracks) && a.tracks.length) {
          const hasAlbumTracks = sqlite
            .prepare('SELECT 1 FROM album_tracks WHERE album_id = ? LIMIT 1')
            .get(a.album_id);
          if (!hasAlbumTracks) {
            a.tracks.forEach((ref, idx) => {
              if (!imported.has(ref.id)) return;
              const disc = Math.max(1, Number(ref.disc_number || 1) || 1);
              const pos = Math.max(1, Number(ref.track_position || idx + 1) || idx + 1);
              stmtInsertAlbumTrack.run(a.album_id, ref.id, disc, pos);
            });
          }
        }
      }
      return count;
    });
  }

  function getTasteArtists() {
    return sqlite
      .prepare(
        'SELECT artist_id, name, picture_url, position FROM taste_artists ORDER BY position ASC, added_at DESC',
      )
      .all()
      .map((r) => ({
        id: Number(r.artist_id),
        name: r.name || '',
        picture_url: r.picture_url || '',
        position: Number(r.position || 0),
      }));
  }

  function setTasteArtists(artists = []) {
    const now = Date.now();
    const saved = [];
    const seen = new Set();
    runTransaction(() => {
      const prevFollowed = sqlite
        .prepare('SELECT artist_id FROM followed_artists')
        .all()
        .map((r) => Number(r.artist_id));
      sqlite.prepare('DELETE FROM taste_artists').run();
      const ins = sqlite.prepare(
        'INSERT INTO taste_artists (artist_id, name, picture_url, position, added_at) VALUES (?, ?, ?, ?, ?)',
      );
      artists.forEach((a, pos) => {
        const id = Number(a?.id ?? a?.artist_id ?? 0);
        if (!Number.isFinite(id) || id <= 0 || seen.has(id) || saved.length >= 500) return;
        seen.add(id);
        const name = String(a?.name || '').trim() || `Artist #${id}`;
        const pic = String(a?.picture_url || '').trim();
        ins.run(id, name, pic, pos, now);
        stmtUpsertFollowedArtist.run(id, name, pic, now);
        stmtClearTombstone.run(`followedArtists:${id}`);
        saved.push({ id, name, picture_url: pic, position: pos });
      });
      for (const oldId of prevFollowed) {
        if (!seen.has(oldId)) {
          stmtDeleteFollowedArtist.run(oldId);
          stmtRecordTombstone.run(
            `followedArtists:${oldId}`,
            'followedArtists',
            String(oldId),
            now,
          );
        }
      }
    });
    return saved;
  }

  function getWaveRecentTrackIds(sinceMs, limit = 400) {
    return sqlite
      .prepare(
        'SELECT DISTINCT track_id FROM wave_history WHERE played_at >= ? ORDER BY played_at DESC LIMIT ?',
      )
      .all(sinceMs, Math.max(1, Math.min(1000, Number(limit) || 400)))
      .map((r) => r.track_id);
  }

  function getWaveRecentArtistCounts(sinceMs) {
    const out = {};
    for (const r of sqlite
      .prepare(
        'SELECT artist_id, COUNT(*) AS cnt FROM wave_history WHERE artist_id > 0 AND played_at >= ? GROUP BY artist_id',
      )
      .all(sinceMs)) {
      out[Number(r.artist_id)] = Number(r.cnt || 0);
    }
    return out;
  }

  function recordWavePlay(trackId, artistId, mood, sessionId, outcome) {
    if (!trackId) return;
    sqlite
      .prepare(
        'INSERT INTO wave_history (track_id, artist_id, mood, session_id, played_at, outcome) VALUES (?, ?, ?, ?, ?, ?)',
      )
      .run(
        String(trackId),
        Number(artistId || 0),
        String(mood || 'any'),
        String(sessionId || ''),
        Date.now(),
        String(outcome || 'started'),
      );
  }

  function getCachedGraphNeighborsBySource(artistId, source, maxAgeMs) {
    const minTs = Date.now() - maxAgeMs;
    return sqlite
      .prepare(
        'SELECT related_artist_id AS artist_id, related_name AS name, related_picture AS picture_url, weight, source FROM artist_graph_cache WHERE artist_id = ? AND source = ? AND updated_at >= ? ORDER BY weight DESC',
      )
      .all(Number(artistId), String(source), minTs)
      .map((r) => ({
        artist_id: Number(r.artist_id),
        name: r.name || '',
        picture_url: r.picture_url || '',
        weight: Number(r.weight || 1),
        source: r.source || source,
      }));
  }

  function saveGraphNeighbors(artistId, source, neighbors = []) {
    if (!artistId || !Array.isArray(neighbors) || !neighbors.length) return;
    const now = Date.now();
    const stmt = sqlite.prepare(`
      INSERT INTO artist_graph_cache (artist_id, related_artist_id, related_name, related_picture, source, weight, updated_at)
      VALUES (?, ?, ?, ?, ?, ?, ?)
      ON CONFLICT(artist_id, related_artist_id, source) DO UPDATE SET
        related_name = CASE WHEN excluded.related_name != '' THEN excluded.related_name ELSE artist_graph_cache.related_name END,
        related_picture = CASE WHEN excluded.related_picture != '' THEN excluded.related_picture ELSE artist_graph_cache.related_picture END,
        weight = excluded.weight,
        updated_at = excluded.updated_at
    `);
    runTransaction(() => {
      for (const n of neighbors) {
        const rid = Number(n?.artist_id || n?.id || 0);
        if (!rid || rid === Number(artistId)) continue;
        stmt.run(
          Number(artistId),
          rid,
          String(n.name || ''),
          String(n.picture_url || ''),
          String(source),
          Number(n.weight || 1),
          now,
        );
      }
    });
  }

  function getWaveRadioCache(seedKey, maxAgeMs) {
    const row = sqlite
      .prepare('SELECT tracks_json FROM wave_radio_cache WHERE seed_key = ? AND updated_at >= ?')
      .get(String(seedKey), Date.now() - maxAgeMs);
    if (!row?.tracks_json) return null;
    try {
      const parsed = JSON.parse(row.tracks_json);
      return Array.isArray(parsed) ? parsed : null;
    } catch {
      return null;
    }
  }

  function saveWaveRadioCache(seedKey, source, tracks = []) {
    if (!seedKey) return;
    sqlite
      .prepare(
        `INSERT INTO wave_radio_cache (seed_key, source, tracks_json, updated_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(seed_key) DO UPDATE SET
           source = excluded.source,
           tracks_json = excluded.tracks_json,
           updated_at = excluded.updated_at`,
      )
      .run(String(seedKey), String(source), JSON.stringify(tracks || []), Date.now());
  }

  function getGeniusCache(trackId) {
    const row = sqlite
      .prepare('SELECT * FROM genius_cache WHERE track_id = ?')
      .get(String(trackId));
    if (!row) return null;
    return {
      track_id: row.track_id,
      song_id: Number(row.song_id || 0),
      title: row.title || '',
      artist: row.artist || '',
      url: row.url || '',
      about: row.about || '',
      lyrics_html: row.lyrics_html || '',
      lines_json: row.lines_json || '[]',
      annotations_json: row.annotations_json || '{}',
      status: row.status || 'not_found',
      source: row.source || 'genius',
      updated_at: Number(row.updated_at || 0),
    };
  }

  function saveGeniusCache(entry) {
    if (!entry?.track_id) return;
    sqlite
      .prepare(
        `INSERT INTO genius_cache (
          track_id, song_id, title, artist, url, about, lyrics_html, lines_json, annotations_json, status, source, updated_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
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
          updated_at = excluded.updated_at`,
      )
      .run(
        String(entry.track_id),
        Number(entry.song_id || 0),
        String(entry.title || ''),
        String(entry.artist || ''),
        String(entry.url || ''),
        String(entry.about || ''),
        String(entry.lyrics_html || ''),
        String(entry.lines_json || '[]'),
        String(entry.annotations_json || '{}'),
        String(entry.status || 'not_found'),
        String(entry.source || 'genius'),
        Number(entry.updated_at || Date.now()),
      );
  }

  function close() {
    sqlite.close();
  }

  return {
    dbPath,
    mergeCollections,
    linkedJobIds: () =>
      new Set(
        sqlite
          .prepare("SELECT job_id FROM tracks WHERE job_id IS NOT NULL AND source = 'deezer'")
          .all()
          .map((row) => row.job_id),
      ),
    upsertTrack,
    upsertTracks,
    getTrack,
    setTrackJobId,
    setFavorite,
    getFavorites,
    getSavedTracks: () => listSaved.all().map(hydrateTrack),
    setSavedTrack,
    getPlaylists,
    getPlaylist,
    createPlaylist,
    updatePlaylist,
    deletePlaylist,
    addTrackToPlaylist,
    removeTrackFromPlaylist,
    movePlaylistTrack,
    reorderPlaylistTracks,
    duplicatePlaylist,
    getFollowedArtists,
    followArtist,
    unfollowArtist,
    getTasteArtists,
    setTasteArtists,
    getWaveRecentTrackIds,
    getWaveRecentArtistCounts,
    recordWavePlay,
    getSavedAlbums,
    getSavedAlbum,
    getAlbumTracks,
    setAlbumTracks,
    saveAlbum,
    unsaveAlbum,
    recordPlay,
    recordPlayOutcome,
    getHistory,
    clearHistory,
    getDislikes,
    dislikeTrack,
    dislikeArtist,
    removeDislike,
    recordTombstone,
    clearTombstone,
    getTombstones,
    getSyncMeta,
    setSyncMeta,
    recordSearch,
    getSearchHistory,
    removeSearchHistory,
    clearSearchHistory,
    getMapping,
    saveMapping,
    deleteMapping,
    getAudioCache,
    touchAudioCache,
    saveAudioCache,
    deleteAudioCache,
    listAudioCacheLRU,
    audioCacheStats,
    getCachedTrackIds,
    getPinnedCachedTrackIds,
    getLyrics,
    saveLyrics,
    updateLyricsOffset,
    getLyricsOffset,
    getAllLyricsOffsets,
    setLyricsOffset,
    getCachedGraphNeighborsBySource,
    saveGraphNeighbors,
    getWaveRadioCache,
    saveWaveRadioCache,
    getGeniusCache,
    saveGeniusCache,
    close,
  };
}
