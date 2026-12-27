import { randomBytes } from 'node:crypto';
import { existsSync, readFileSync, mkdirSync, writeFileSync, unlinkSync } from 'node:fs';
import path from 'node:path';

const REQUIRED_CONFIG_KEYS = ['apiKey', 'authDomain', 'projectId'];
const STATE_TTL_MS = 5 * 60 * 1000;

export const DEFAULT_FIREBASE_CONFIG = {
  apiKey: 'AIzaSyBU7VUpsaSvjcpfEq1aPrnc9Og7G31EJAs',
  authDomain: 'yoump3-sync-eec2c.firebaseapp.com',
  projectId: 'yoump3-sync-eec2c',
  storageBucket: 'yoump3-sync-eec2c.firebasestorage.app',
  messagingSenderId: '997800534925',
  appId: '1:997800534925:web:7a6096ff434241f90153c4',
};

export function safeDocId(raw) {
  return String(raw || '')
    .replace(/[^a-zA-Z0-9_-]/g, '_')
    .slice(0, 160);
}

/**
 * Parses either a raw JSON object string or a pasted Firebase Console JS snippet:
 * `const firebaseConfig = { apiKey: "...", authDomain: "...", projectId: "..." };`
 */
export function parseFirebaseConfig(input) {
  let obj = input;
  if (typeof input === 'string') {
    const trimmed = input.trim();
    if (!trimmed) throw Object.assign(new Error('Вставьте firebaseConfig'), { status: 400 });
    try {
      obj = JSON.parse(trimmed);
    } catch {
      const start = trimmed.indexOf('{');
      const end = trimmed.lastIndexOf('}');
      if (start < 0 || end <= start) {
        throw Object.assign(new Error('Не удалось распознать объект firebaseConfig'), {
          status: 400,
        });
      }
      const body = trimmed.slice(start, end + 1);
      // Extract quoted/unquoted key-value pairs safely without eval()
      const parsed = {};
      const pairRe = /["']?([a-zA-Z0-9_]+)["']?\s*:\s*(?:"([^"]*)"|'([^']*)'|([^,}\s]+))/g;
      let match;
      while ((match = pairRe.exec(body)) !== null) {
        const key = match[1];
        const val = match[2] ?? match[3] ?? match[4] ?? '';
        if (val === 'true') parsed[key] = true;
        else if (val === 'false') parsed[key] = false;
        else if (/^\d+$/.test(val)) parsed[key] = Number(val);
        else parsed[key] = String(val).trim();
      }
      obj = parsed;
    }
  }
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) {
    throw Object.assign(new Error('Ожидается объект firebaseConfig'), { status: 400 });
  }
  for (const key of REQUIRED_CONFIG_KEYS) {
    if (!String(obj[key] || '').trim()) {
      throw Object.assign(new Error(`В конфиге отсутствует обязательное поле: ${key}`), {
        status: 400,
      });
    }
  }
  return {
    apiKey: String(obj.apiKey).trim(),
    authDomain: String(obj.authDomain).trim(),
    projectId: String(obj.projectId).trim(),
    storageBucket: obj.storageBucket ? String(obj.storageBucket).trim() : '',
    messagingSenderId: obj.messagingSenderId ? String(obj.messagingSenderId).trim() : '',
    appId: obj.appId ? String(obj.appId).trim() : '',
  };
}

// --- Firestore REST Value Encoding / Decoding ---
export function toFirestoreValue(val) {
  if (val === null || val === undefined) return { nullValue: null };
  if (typeof val === 'boolean') return { booleanValue: val };
  if (typeof val === 'number') {
    if (Number.isInteger(val)) return { integerValue: String(val) };
    return { doubleValue: Number.isFinite(val) ? val : 0 };
  }
  if (typeof val === 'string') return { stringValue: val };
  if (Array.isArray(val)) {
    return { arrayValue: { values: val.map((v) => toFirestoreValue(v)) } };
  }
  if (typeof val === 'object') {
    const fields = {};
    for (const [k, v] of Object.entries(val)) {
      if (v !== undefined) fields[k] = toFirestoreValue(v);
    }
    return { mapValue: { fields } };
  }
  return { stringValue: String(val) };
}

export function fromFirestoreValue(fv) {
  if (!fv || typeof fv !== 'object') return null;
  if ('nullValue' in fv) return null;
  if ('booleanValue' in fv) return Boolean(fv.booleanValue);
  if ('integerValue' in fv) return Number(fv.integerValue);
  if ('doubleValue' in fv) return Number(fv.doubleValue);
  if ('stringValue' in fv) return String(fv.stringValue);
  if ('arrayValue' in fv) {
    return Array.isArray(fv.arrayValue?.values)
      ? fv.arrayValue.values.map((v) => fromFirestoreValue(v))
      : [];
  }
  if ('mapValue' in fv) {
    const out = {};
    const fields = fv.mapValue?.fields || {};
    for (const [k, v] of Object.entries(fields)) {
      out[k] = fromFirestoreValue(v);
    }
    return out;
  }
  return null;
}

export function toFirestoreDoc(data) {
  const fields = {};
  for (const [k, v] of Object.entries(data || {})) {
    if (v !== undefined) fields[k] = toFirestoreValue(v);
  }
  return { fields };
}

export function fromFirestoreDoc(doc) {
  if (!doc?.fields) return null;
  const out = {};
  for (const [k, v] of Object.entries(doc.fields)) {
    out[k] = fromFirestoreValue(v);
  }
  if (doc.name) {
    const parts = doc.name.split('/');
    out._docId = parts[parts.length - 1];
  }
  return out;
}

function readJsonSafe(filePath) {
  try {
    if (!existsSync(filePath)) return null;
    return JSON.parse(readFileSync(filePath, 'utf8'));
  } catch {
    return null;
  }
}

function writeJsonSafe(filePath, data) {
  mkdirSync(path.dirname(filePath), { recursive: true });
  writeFileSync(filePath, JSON.stringify(data, null, 2), { encoding: 'utf8', mode: 0o600 });
}

function syncSafeUrl(url) {
  const s = String(url || '').trim();
  return /^https?:\/\//i.test(s) ? s.slice(0, 2048) : '';
}

function compactTrack(t) {
  return {
    id: String(t.id || ''),
    title: String(t.title || '').slice(0, 300),
    artist: String(t.artist || '').slice(0, 300),
    artistId: Math.max(0, Math.round(Number(t.artist_id || 0))),
    album: String(t.album || '').slice(0, 300),
    albumId: Math.max(0, Math.round(Number(t.album_id || 0))),
    durationSec: Math.max(0, Number(t.duration_sec || 0)),
    coverUrl: syncSafeUrl(t.cover_url),
    source: ['deezer', 'youtube', 'soundcloud', 'local'].includes(t.source) ? t.source : 'deezer',
    sourceUrl: syncSafeUrl(t.source_url),
  };
}

export function createFirebaseSync({
  downloadsDir,
  db,
  fetchImpl = globalThis.fetch,
  deviceName = 'desktop-win',
}) {
  const configPath = path.join(downloadsDir, 'firebase-config.json');
  const sessionPath = path.join(downloadsDir, 'firebase-session.json');

  let config = process.env.YOUMP3_FIREBASE_CONFIG
    ? (() => {
        try {
          return parseFirebaseConfig(process.env.YOUMP3_FIREBASE_CONFIG);
        } catch {
          return { ...DEFAULT_FIREBASE_CONFIG };
        }
      })()
    : readJsonSafe(configPath) || { ...DEFAULT_FIREBASE_CONFIG };

  let session = readJsonSafe(sessionPath);
  const pendingStates = new Map();
  let syncStatus = 'idle'; // 'idle' | 'syncing' | 'synced' | 'offline' | 'error'
  let lastSyncedAt = Number(db?.getSyncMeta?.('lastSyncedAt') || 0) || null;
  let lastError = '';
  let syncPromise = null;
  let pushTimer = null;
  let pullTimer = null;

  function publicState() {
    return {
      configured: Boolean(config?.apiKey && config?.projectId),
      projectId: config?.projectId || '',
      signedIn: Boolean(session?.uid && session?.refreshToken),
      user: session?.uid
        ? {
            uid: session.uid,
            email: session.email || '',
            displayName: session.displayName || '',
            photoURL: session.photoURL || '',
          }
        : null,
      status: syncStatus,
      lastSyncedAt,
      error: lastError,
    };
  }

  function getWebConfig() {
    return config ? { ...config } : null;
  }

  function saveConfig(rawInput) {
    const parsed = parseFirebaseConfig(rawInput);
    config = parsed;
    writeJsonSafe(configPath, parsed);
    lastError = '';
    return publicState();
  }

  function createAuthState() {
    const now = Date.now();
    for (const [k, exp] of pendingStates) {
      if (now >= exp) pendingStates.delete(k);
    }
    const nonce = randomBytes(24).toString('base64url');
    pendingStates.set(nonce, now + STATE_TTL_MS);
    return nonce;
  }

  function consumeAuthState(nonce) {
    if (!nonce || typeof nonce !== 'string') return false;
    const exp = pendingStates.get(nonce);
    if (!exp) return false;
    pendingStates.delete(nonce);
    return Date.now() < exp;
  }

  async function completeGoogleLogin(payload) {
    if (!consumeAuthState(payload?.state)) {
      throw Object.assign(new Error('Недействительный или истёкший токен входа'), { status: 403 });
    }
    if (!payload.uid || !payload.idToken || !payload.refreshToken) {
      throw Object.assign(new Error('Неполные данные авторизации Google'), { status: 400 });
    }
    const expiresInSec = Math.max(60, Number(payload.expiresIn || 3600));
    session = {
      uid: String(payload.uid),
      email: String(payload.email || ''),
      displayName: String(payload.displayName || ''),
      photoURL: String(payload.photoURL || ''),
      idToken: String(payload.idToken),
      refreshToken: String(payload.refreshToken),
      expiresAt: Date.now() + expiresInSec * 1000,
    };
    writeJsonSafe(sessionPath, session);
    lastError = '';
    startPeriodicPull();
    // Run initial merge sync right after login
    await syncNow().catch(() => {});
    return publicState();
  }

  function logout() {
    stopTimers();
    session = null;
    syncStatus = 'idle';
    lastError = '';
    try {
      if (existsSync(sessionPath)) unlinkSync(sessionPath);
    } catch {}
    return publicState();
  }

  async function ensureIdToken() {
    if (!config?.apiKey || !session?.refreshToken) {
      throw Object.assign(new Error('Требуется вход через Google'), { status: 401 });
    }
    if (session.idToken && session.expiresAt && Date.now() < session.expiresAt - 60_000) {
      return session.idToken;
    }
    const res = await fetchImpl(
      `https://securetoken.googleapis.com/v1/token?key=${encodeURIComponent(config.apiKey)}`,
      {
        method: 'POST',
        headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
        body: new URLSearchParams({
          grant_type: 'refresh_token',
          refresh_token: session.refreshToken,
        }).toString(),
      },
    );
    if (!res.ok) {
      throw Object.assign(new Error('Не удалось обновить сессию Google'), { status: 401 });
    }
    const data = await res.json();
    session.idToken = String(data.id_token || '');
    session.refreshToken = String(data.refresh_token || session.refreshToken);
    session.expiresAt = Date.now() + Number(data.expires_in || 3600) * 1000;
    writeJsonSafe(sessionPath, session);
    return session.idToken;
  }

  function docBaseUrl(collection, docId = '') {
    const base = `https://firestore.googleapis.com/v1/projects/${encodeURIComponent(config.projectId)}/databases/(default)/documents/users/${encodeURIComponent(session.uid)}/${collection}`;
    return docId ? `${base}/${encodeURIComponent(docId)}` : base;
  }

  async function firestoreRequest(url, options = {}, retried = false) {
    const token = await ensureIdToken();
    const res = await fetchImpl(url, {
      ...options,
      headers: {
        Authorization: `Bearer ${token}`,
        'Content-Type': 'application/json',
        ...(options.headers || {}),
      },
    });
    if (res.status === 401 && !retried) {
      session.expiresAt = 0;
      return firestoreRequest(url, options, true);
    }
    if (res.status === 404) return null;
    if (!res.ok) {
      const text = await res.text().catch(() => '');
      throw Object.assign(new Error(`Firestore HTTP ${res.status}: ${text.slice(0, 160)}`), {
        status: res.status,
      });
    }
    return res.json();
  }

  async function listCollection(collection) {
    const docs = [];
    let pageToken = '';
    do {
      const url =
        docBaseUrl(collection) +
        `?pageSize=200${pageToken ? `&pageToken=${encodeURIComponent(pageToken)}` : ''}`;
      const res = await firestoreRequest(url, { method: 'GET' });
      if (!res) break;
      for (const rawDoc of res.documents || []) {
        const parsed = fromFirestoreDoc(rawDoc);
        if (parsed) docs.push(parsed);
      }
      pageToken = res.nextPageToken || '';
    } while (pageToken);
    return docs;
  }

  async function putDoc(collection, docId, payload) {
    return firestoreRequest(docBaseUrl(collection, docId), {
      method: 'PATCH',
      body: JSON.stringify(toFirestoreDoc(payload)),
    });
  }

  async function syncNow() {
    if (!config?.projectId || !session?.uid) return publicState();
    if (syncPromise) return syncPromise;

    syncStatus = 'syncing';
    lastError = '';
    syncPromise = (async () => {
      try {
        const now = Date.now();
        const tombstones = new Map(
          (db.getTombstones?.() || []).map((t) => [t.entity_key, t.deleted_at]),
        );

        // 1. Update profile meta
        await putDoc('profile', 'meta', {
          schemaVersion: 1,
          displayName: session.displayName || '',
          email: session.email || '',
          photoURL: session.photoURL || '',
          updatedAt: now,
          lastDevice: deviceName,
        });

        // 2. Pull remote collections in parallel
        const [
          remoteFavs,
          remotePlaylists,
          remoteAlbums,
          remoteArtists,
          remoteDislikes,
          remoteLyricsOffsets,
        ] = await Promise.all([
          listCollection('favorites'),
          listCollection('playlists'),
          listCollection('savedAlbums'),
          listCollection('followedArtists'),
          listCollection('dislikes'),
          listCollection('lyricsOffsets').catch(() => []),
        ]);

        // --- Merge Favorites (union + LWW + tombstones) ---
        const localFavs = new Map(db.getFavorites().map((t) => [t.id, t]));
        const remoteFavMap = new Map(remoteFavs.map((d) => [d.trackId || d._docId, d]));
        for (const [tid, r] of remoteFavMap) {
          const ts = Number(r.updatedAt || r.addedAt || 0);
          const localDel = tombstones.get(`favorites:${tid}`) || 0;
          if (r.deletedAt && Number(r.deletedAt) >= (localFavs.get(tid)?.added_at || 0)) {
            if (localFavs.has(tid)) db.setFavorite(tid, false);
          } else if (!r.deletedAt && r.isFavorite && ts > localDel) {
            if (!localFavs.has(tid)) {
              db.upsertTrack({
                id: tid,
                source: r.source || 'deezer',
                title: r.title || '',
                artist: r.artist || '',
                artist_id: Number(r.artistId || 0),
                album: r.album || '',
                album_id: Number(r.albumId || 0),
                duration_sec: Number(r.durationSec || 0),
                cover_url: r.coverUrl || '',
                source_url: r.sourceUrl || '',
                added_at: Number(r.addedAt || now),
              });
              db.setFavorite(tid, true);
              db.clearTombstone?.('favorites', tid);
            }
          }
        }
        for (const [tid, t] of localFavs) {
          const r = remoteFavMap.get(tid);
          const localAt = Number(t.added_at || now);
          if (!r || (r.deletedAt && localAt > Number(r.deletedAt))) {
            const c = compactTrack(t);
            await putDoc('favorites', safeDocId(tid), {
              trackId: c.id,
              title: c.title,
              artist: c.artist,
              artistId: c.artistId,
              album: c.album,
              albumId: c.albumId,
              durationSec: c.durationSec,
              coverUrl: c.coverUrl,
              source: c.source,
              sourceUrl: c.sourceUrl,
              isFavorite: true,
              addedAt: localAt,
              updatedAt: localAt,
              deletedAt: null,
            });
          }
        }
        for (const tb of db.getTombstones?.() || []) {
          if (tb.collection === 'favorites' && !localFavs.has(tb.doc_id)) {
            const r = remoteFavMap.get(tb.doc_id);
            if (r && !r.deletedAt && tb.deleted_at > Number(r.updatedAt || 0)) {
              await putDoc('favorites', safeDocId(tb.doc_id), {
                ...r,
                isFavorite: false,
                updatedAt: tb.deleted_at,
                deletedAt: tb.deleted_at,
              });
            }
          }
        }

        // --- Merge Playlists (union + LWW + tombstones) ---
        const localPls = new Map(db.getPlaylists().map((p) => [p.id, p]));
        const remotePlMap = new Map(remotePlaylists.map((d) => [d.id || d._docId, d]));
        for (const [pid, r] of remotePlMap) {
          const local = localPls.get(pid);
          const localDel = tombstones.get(`playlists:${pid}`) || 0;
          const rUpdated = Number(r.updatedAt || 0);
          if (r.deletedAt) {
            if (local && Number(r.deletedAt) >= Number(local.updated_at || 0)) {
              db.deletePlaylist(pid);
            }
            continue;
          }
          if (localDel > rUpdated) continue;
          if (!local || rUpdated > Number(local.updated_at || 0)) {
            const tracks = Array.isArray(r.tracks)
              ? r.tracks.map((t) => ({
                  id: String(t.id || ''),
                  title: String(t.title || ''),
                  artist: String(t.artist || ''),
                  artist_id: Number(t.artistId || 0),
                  album: String(t.album || ''),
                  album_id: Number(t.albumId || 0),
                  duration_sec: Number(t.durationSec || 0),
                  cover_url: String(t.coverUrl || ''),
                  source: t.source || 'deezer',
                  source_url: String(t.sourceUrl || ''),
                }))
              : [];
            if (local) {
              db.updatePlaylist(pid, {
                title: r.title || local.title,
                description: r.description ?? local.description,
                cover_url: r.coverUrl ?? local.cover_url,
              });
              if (tracks.length) {
                db.upsertTracks(tracks);
                db.reorderPlaylistTracks(
                  pid,
                  tracks.map((t) => t.id),
                );
              }
            } else {
              // Create with preserved remote playlist ID so PC & Android share the exact same doc ID
              db.upsertTracks(tracks);
              const created = db.createPlaylist({
                id: pid,
                title: r.title || 'Плейлист',
                description: r.description || '',
                cover_url: r.coverUrl || '',
                tracks,
              });
              localPls.set(created.id, created);
            }
          }
        }
        for (const [pid, p] of localPls) {
          const r = remotePlMap.get(pid);
          if (!r || Number(p.updated_at || 0) > Number(r.updatedAt || 0)) {
            const compactTracks = (p.tracks || []).map(compactTrack);
            await putDoc('playlists', safeDocId(pid), {
              id: pid,
              title: String(p.title || '').slice(0, 200),
              description: String(p.description || '').slice(0, 1000),
              coverUrl: syncSafeUrl(p.cover_url),
              trackIds: compactTracks.map((t) => t.id),
              tracks: compactTracks,
              createdAt: Number(p.created_at || now),
              updatedAt: Number(p.updated_at || now),
              deletedAt: null,
            });
          }
        }
        for (const tb of db.getTombstones?.() || []) {
          if (tb.collection === 'playlists' && !localPls.has(tb.doc_id)) {
            const r = remotePlMap.get(tb.doc_id);
            if (r && !r.deletedAt && tb.deleted_at > Number(r.updatedAt || 0)) {
              await putDoc('playlists', safeDocId(tb.doc_id), {
                id: tb.doc_id,
                title: String(r.title || 'Deleted').slice(0, 200),
                description: String(r.description || '').slice(0, 1000),
                coverUrl: String(r.coverUrl || '').slice(0, 2048),
                trackIds: [],
                tracks: [],
                createdAt: Number(r.createdAt || tb.deleted_at),
                updatedAt: tb.deleted_at,
                deletedAt: tb.deleted_at,
              });
            }
          }
        }

        // --- Merge Followed Artists ---
        const localArtists = new Map(db.getFollowedArtists().map((a) => [a.artist_id, a]));
        const remoteArtistMap = new Map(
          remoteArtists.map((d) => [Number(d.artistId || d._docId), d]),
        );
        for (const [aid, r] of remoteArtistMap) {
          if (!aid) continue;
          if (r.deletedAt) {
            if (localArtists.has(aid)) db.unfollowArtist(aid);
          } else if (!localArtists.has(aid)) {
            db.followArtist({
              artist_id: aid,
              name: r.name || '',
              picture_url: r.pictureUrl || '',
              followed_at: Number(r.followedAt || now),
            });
          }
        }
        for (const [aid, a] of localArtists) {
          const r = remoteArtistMap.get(aid);
          if (!r) {
            await putDoc('followedArtists', String(aid), {
              artistId: aid,
              name: String(a.name || '').slice(0, 200),
              pictureUrl: syncSafeUrl(a.picture_url),
              followedAt: Number(a.followed_at || now),
              updatedAt: Number(a.followed_at || now),
              deletedAt: null,
            });
          }
        }
        for (const tb of db.getTombstones?.() || []) {
          if (tb.collection === 'followedArtists') {
            const aid = Number(tb.doc_id);
            const r = remoteArtistMap.get(aid);
            if (
              !localArtists.has(aid) &&
              r &&
              !r.deletedAt &&
              tb.deleted_at > Number(r.updatedAt || 0)
            ) {
              await putDoc('followedArtists', String(aid), {
                artistId: aid,
                name: String(r.name || `Artist #${aid}`).slice(0, 200),
                pictureUrl: String(r.pictureUrl || '').slice(0, 2048),
                followedAt: Number(r.followedAt || tb.deleted_at),
                updatedAt: tb.deleted_at,
                deletedAt: tb.deleted_at,
              });
            }
          }
        }

        // --- Merge Saved Albums ---
        const localAlbums = new Map(db.getSavedAlbums().map((a) => [a.album_id, a]));
        const remoteAlbumMap = new Map(remoteAlbums.map((d) => [Number(d.albumId || d._docId), d]));
        for (const [aid, r] of remoteAlbumMap) {
          if (!aid) continue;
          if (r.deletedAt) {
            if (localAlbums.has(aid)) db.unsaveAlbum(aid);
          } else if (!localAlbums.has(aid)) {
            db.saveAlbum({
              album_id: aid,
              title: r.title || '',
              artist: r.artist || '',
              artist_id: Number(r.artistId || 0),
              cover_url: r.coverUrl || '',
              release_date: r.releaseDate || '',
              saved_at: Number(r.savedAt || now),
            });
            if (Array.isArray(r.tracks) && r.tracks.length) {
              db.setAlbumTracks(
                aid,
                r.tracks.map((t, idx) => ({
                  id: String(t.id || ''),
                  title: String(t.title || ''),
                  artist: String(t.artist || ''),
                  artist_id: Number(t.artistId || 0),
                  album: String(t.album || r.title || ''),
                  album_id: aid,
                  duration_sec: Number(t.durationSec || 0),
                  cover_url: String(t.coverUrl || r.coverUrl || ''),
                  disc_number: Number(t.discNumber || 1),
                  track_position: Number(t.trackPosition || idx + 1),
                })),
              );
            }
          }
        }
        for (const [aid, a] of localAlbums) {
          if (!remoteAlbumMap.has(aid)) {
            const albTracks = (db.getAlbumTracks?.(aid) || []).map((t, idx) => ({
              ...compactTrack(t),
              discNumber: Number(t.disc_number || 1),
              trackPosition: Number(t.track_position || idx + 1),
            }));
            await putDoc('savedAlbums', String(aid), {
              albumId: aid,
              title: String(a.title || '').slice(0, 300),
              artist: String(a.artist || '').slice(0, 300),
              artistId: Number(a.artist_id || 0),
              coverUrl: syncSafeUrl(a.cover_url),
              releaseDate: String(a.release_date || '').slice(0, 40),
              tracks: albTracks,
              savedAt: Number(a.saved_at || now),
              updatedAt: Number(a.saved_at || now),
              deletedAt: null,
            });
          }
        }
        for (const tb of db.getTombstones?.() || []) {
          if (tb.collection === 'savedAlbums') {
            const aid = Number(tb.doc_id);
            const r = remoteAlbumMap.get(aid);
            if (
              !localAlbums.has(aid) &&
              r &&
              !r.deletedAt &&
              tb.deleted_at > Number(r.updatedAt || 0)
            ) {
              await putDoc('savedAlbums', String(aid), {
                albumId: aid,
                title: String(r.title || `Album #${aid}`).slice(0, 300),
                artist: String(r.artist || '').slice(0, 300),
                artistId: Number(r.artistId || 0),
                coverUrl: String(r.coverUrl || '').slice(0, 2048),
                releaseDate: String(r.releaseDate || '').slice(0, 40),
                tracks: [],
                savedAt: Number(r.savedAt || tb.deleted_at),
                updatedAt: tb.deleted_at,
                deletedAt: tb.deleted_at,
              });
            }
          }
        }

        // --- Merge Dislikes ---
        const localDislikes = new Map((db.getDislikes?.() || []).map((d) => [d.item_key, d]));
        const remoteDislikeMap = new Map(remoteDislikes.map((d) => [d.itemKey || d._docId, d]));
        for (const [key, r] of remoteDislikeMap) {
          if (r.deletedAt) {
            if (localDislikes.has(key)) db.removeDislike?.(key);
          } else if (!localDislikes.has(key)) {
            if (r.kind === 'artist' && Number(r.artistId) > 0) {
              db.dislikeArtist?.({ artist_id: Number(r.artistId), name: r.artist || '' });
            } else if (r.trackId) {
              db.dislikeTrack?.({
                id: r.trackId,
                title: r.title || '',
                artist: r.artist || '',
                artist_id: Number(r.artistId || 0),
              });
            }
          }
        }
        for (const [key, d] of localDislikes) {
          if (!remoteDislikeMap.has(key)) {
            await putDoc('dislikes', safeDocId(key), {
              itemKey: key,
              kind: d.kind,
              trackId: d.track_id || '',
              artistId: Number(d.artist_id || 0),
              title: String(d.title || '').slice(0, 300),
              artist: String(d.artist || '').slice(0, 300),
              createdAt: Number(d.created_at || now),
              updatedAt: Number(d.created_at || now),
              deletedAt: null,
            });
          }
        }
        for (const tb of db.getTombstones?.() || []) {
          if (tb.collection === 'dislikes' && !localDislikes.has(tb.doc_id)) {
            const r = remoteDislikeMap.get(tb.doc_id);
            if (r && !r.deletedAt && tb.deleted_at > Number(r.updatedAt || 0)) {
              await putDoc('dislikes', safeDocId(tb.doc_id), {
                itemKey: tb.doc_id,
                kind: r.kind || 'track',
                trackId: r.trackId || '',
                artistId: Number(r.artistId || 0),
                title: String(r.title || '').slice(0, 300),
                artist: String(r.artist || '').slice(0, 300),
                createdAt: Number(r.createdAt || tb.deleted_at),
                updatedAt: tb.deleted_at,
                deletedAt: tb.deleted_at,
              });
            }
          }
        }

        // --- Merge Lyrics Sync Offsets (LWW per track) ---
        const localOffsets = new Map(
          (db.getAllLyricsOffsets?.() || []).map((o) => [o.track_id, o]),
        );
        const remoteOffsetMap = new Map(
          remoteLyricsOffsets.map((d) => [String(d.trackId || d._docId || ''), d]),
        );
        for (const [tid, r] of remoteOffsetMap) {
          if (!tid) continue;
          const rUpdated = Number(r.updatedAt || 0);
          const rOffset = Math.max(-60000, Math.min(60000, Math.round(Number(r.offsetMs || 0))));
          const local = localOffsets.get(tid);
          if (!local || rUpdated > Number(local.updated_at || 0)) {
            const updated = db.setLyricsOffset?.(tid, rOffset, rUpdated || now);
            if (updated) localOffsets.set(tid, updated);
          }
        }
        for (const [tid, o] of localOffsets) {
          const r = remoteOffsetMap.get(tid);
          const lUpdated = Number(o.updated_at || now);
          if (!r || lUpdated > Number(r.updatedAt || 0)) {
            await putDoc('lyricsOffsets', safeDocId(tid), {
              trackId: String(tid).slice(0, 160),
              offsetMs: Math.max(-60000, Math.min(60000, Math.round(Number(o.offset_ms || 0)))),
              updatedAt: lUpdated,
            }).catch(() => {});
          }
        }

        // --- Push recent bounded listening history (last 30 plays) ---
        const recentHist = (db.getHistory?.(30) || []).slice(0, 30);
        for (const h of recentHist) {
          if (!h?.id || !h?.played_at) continue;
          const entryId = safeDocId(`${h.played_at}_${h.id}`);
          await putDoc('history', entryId, {
            trackId: String(h.id).slice(0, 160),
            title: String(h.title || '').slice(0, 300),
            artist: String(h.artist || '').slice(0, 300),
            artistId: Math.max(0, Math.round(Number(h.artist_id || 0))),
            album: String(h.album || '').slice(0, 300),
            albumId: Math.max(0, Math.round(Number(h.album_id || 0))),
            coverUrl: syncSafeUrl(h.cover_url),
            durationSec: Math.max(0, Number(h.duration_sec || 0)),
            playedAt: Number(h.played_at),
            outcome: ['started', 'early_skip', 'mid_skip', 'played', 'completed'].includes(
              h.outcome,
            )
              ? h.outcome
              : 'started',
          }).catch(() => {});
        }

        lastSyncedAt = now;
        db.setSyncMeta?.('lastSyncedAt', String(now));
        syncStatus = 'synced';
        lastError = '';
      } catch (err) {
        const msg = String(err?.message || 'Ошибка синхронизации');
        lastError = msg;
        syncStatus = /fetch|network|ENOTFOUND|ECONN/i.test(msg) ? 'offline' : 'error';
      } finally {
        syncPromise = null;
      }
      return publicState();
    })();
    return syncPromise;
  }

  function schedulePush() {
    if (!config?.projectId || !session?.uid) return;
    clearTimeout(pushTimer);
    pushTimer = setTimeout(() => {
      void syncNow();
    }, 2500);
    pushTimer.unref?.();
  }

  function startPeriodicPull() {
    if (pullTimer || !config?.projectId || !session?.uid) return;
    pullTimer = setInterval(() => {
      void syncNow();
    }, 60_000);
    pullTimer.unref?.();
  }

  function stopTimers() {
    clearTimeout(pushTimer);
    clearInterval(pullTimer);
    pushTimer = null;
    pullTimer = null;
  }

  if (config?.projectId && session?.uid) {
    startPeriodicPull();
  }

  return {
    getState: publicState,
    getWebConfig,
    saveConfig,
    createAuthState,
    consumeAuthState,
    completeGoogleLogin,
    logout,
    syncNow,
    schedulePush,
    stopTimers,
  };
}
