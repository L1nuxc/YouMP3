import { Readable } from 'node:stream';
import { createHash } from 'node:crypto';
import { mkdir, readFile, stat, unlink, writeFile } from 'node:fs/promises';
import path from 'node:path';

const COVER_ALLOWLIST = [
  'https://e-cdns-images.dzcdn.net/',
  'https://cdns-images.dzcdn.net/',
  'https://cdn-images.dzcdn.net/',
  'https://api.deezer.com/',
  'https://i.ytimg.com/',
  'https://lh3.googleusercontent.com/',
  'https://i1.sndcdn.com/',
];

function json(res, status, data) {
  res.writeHead(status, { 'Content-Type': 'application/json; charset=utf-8' });
  res.end(JSON.stringify(data));
}

async function bodyJSON(req, limit = 262144, { optional = false } = {}) {
  let size = 0;
  const chunks = [];
  for await (const chunk of req) {
    size += chunk.length;
    if (size > limit) throw Object.assign(new Error('Слишком большой запрос'), { status: 413 });
    chunks.push(chunk);
  }
  const raw = Buffer.concat(chunks);
  if (!raw.length && optional) return {};
  try {
    const b = JSON.parse(raw);
    if (!b || typeof b !== 'object' || Array.isArray(b)) throw new Error();
    return b;
  } catch {
    throw Object.assign(new Error('Ожидается объект JSON'), { status: 400 });
  }
}

function decodeSegment(raw) {
  try {
    return decodeURIComponent(raw);
  } catch {
    throw Object.assign(new Error('Некорректный идентификатор'), { status: 400 });
  }
}

function isAllowedCoverUrl(rawUrl) {
  if (!rawUrl || typeof rawUrl !== 'string') return false;
  let parsed;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return false;
  }
  if (parsed.protocol !== 'https:' || parsed.username || parsed.password || parsed.port) {
    return false;
  }
  return COVER_ALLOWLIST.some((prefix) => parsed.href.startsWith(prefix));
}

export function createMusicRouter({
  db,
  catalog,
  resolver,
  lyrics,
  jobs,
  downloads,
  enqueueDownload,
  settings,
  onLibraryMutate,
}) {
  const coverMemCache = new Map();
  const COVER_MEM_LIMIT = 240;
  function putCoverMem(key, entry) {
    if (coverMemCache.size >= COVER_MEM_LIMIT) {
      const oldest = coverMemCache.keys().next().value;
      if (oldest !== undefined) coverMemCache.delete(oldest);
    }
    coverMemCache.set(key, entry);
  }

  async function resolveTrackRecord(id, bodyTrack = null, searchParams = null) {
    if (bodyTrack && typeof bodyTrack === 'object') {
      const normalized = { ...bodyTrack, id: bodyTrack.id || id };
      return db.upsertTrack(normalized);
    }
    const existing = db.getTrack(id);
    if (existing) return existing;

    if (searchParams) {
      const title = searchParams.get('title') || '';
      const artist = searchParams.get('artist') || '';
      const album = searchParams.get('album') || '';
      const duration = Number(searchParams.get('duration') || 0);
      const sourceUrl = searchParams.get('source_url') || '';
      if (title || sourceUrl) {
        const source = id.startsWith('dz:')
          ? 'deezer'
          : id.startsWith('sc:')
            ? 'soundcloud'
            : id.startsWith('yt:')
              ? 'youtube'
              : sourceUrl.includes('soundcloud.com')
                ? 'soundcloud'
                : 'youtube';
        return db.upsertTrack({
          id,
          source,
          deezer_id: id.startsWith('dz:') ? Number(id.slice(3)) || 0 : 0,
          title: title || 'Без названия',
          artist,
          album,
          duration_sec: Number.isFinite(duration) ? duration : 0,
          source_url: sourceUrl,
        });
      }
    }

    if (id.startsWith('dz:') && catalog?.getTrack) {
      try {
        const fetched = await catalog.getTrack(id.slice(3));
        if (fetched) return db.upsertTrack(fetched);
      } catch {}
    }
    return null;
  }

  function buildUserProfile() {
    const artistMap = new Map();
    const addArtist = (id, name, weight) => {
      const aid = Number(id || 0);
      if (aid <= 0) return;
      const prev = artistMap.get(aid);
      if (prev) {
        prev.weight += weight;
        if (!prev.name && name) prev.name = name;
      } else {
        artistMap.set(aid, { id: aid, name: String(name || ''), weight });
      }
    };
    const albumIds = [];
    const seenAlb = new Set();
    const addAlbumId = (id) => {
      const aid = Number(id || 0);
      if (aid > 0 && !seenAlb.has(aid)) {
        seenAlb.add(aid);
        albumIds.push(aid);
      }
    };

    const favorites = db.getFavorites();
    const followed = db.getFollowedArtists();
    const tasteArtists = db.getTasteArtists ? db.getTasteArtists() : [];
    const playlists = db.getPlaylists ? db.getPlaylists() : [];
    const savedAlbums = db.getSavedAlbums();
    const history = db.getHistory(160);
    const dislikes = db.getDislikes ? db.getDislikes() : [];
    const dislikedTrackIds = dislikes
      .filter((d) => d.kind === 'track' && d.track_id)
      .map((d) => d.track_id);
    const dislikedArtistIds = dislikes
      .filter((d) => d.kind === 'artist' && d.artist_id > 0)
      .map((d) => d.artist_id);
    const dislikedArtistSet = new Set(dislikedArtistIds);

    // Explicit positive taste weights
    for (const a of tasteArtists) addArtist(a.id, a.name, 14);
    for (const a of followed) addArtist(a.artist_id, a.name, 8);
    const favCap = new Map();
    for (const t of favorites) {
      if (t.artist_id > 0) {
        const prev = favCap.get(t.artist_id) || 0;
        if (prev < 20) {
          const delta = Math.min(5, 20 - prev);
          favCap.set(t.artist_id, prev + delta);
          addArtist(t.artist_id, t.artist, delta);
        }
      }
      for (const c of t.contributors || []) {
        if (c.id > 0 && c.id !== t.artist_id) {
          const prev = favCap.get(c.id) || 0;
          if (prev < 12) {
            const delta = Math.min(2.5, 12 - prev);
            favCap.set(c.id, prev + delta);
            addArtist(c.id, c.name, delta);
          }
        }
      }
      addAlbumId(t.album_id);
    }
    const plCap = new Map();
    for (const pl of playlists) {
      for (const t of pl.tracks || []) {
        if (t.artist_id > 0) {
          const prev = plCap.get(t.artist_id) || 0;
          if (prev < 12) {
            const delta = Math.min(3, 12 - prev);
            plCap.set(t.artist_id, prev + delta);
            addArtist(t.artist_id, t.artist, delta);
          }
        }
        for (const c of t.contributors || []) {
          if (c.id > 0 && c.id !== t.artist_id) {
            const prev = plCap.get(c.id) || 0;
            if (prev < 8) {
              const delta = Math.min(1.5, 8 - prev);
              plCap.set(c.id, prev + delta);
              addArtist(c.id, c.name, delta);
            }
          }
        }
      }
    }
    for (const alb of savedAlbums) {
      addArtist(alb.artist_id, alb.artist, 4);
      addAlbumId(alb.album_id);
    }

    // Behavioral listening weights (skip penalties vs completion rewards)
    const completedCounts = new Map();
    for (let i = 0; i < history.length; i++) {
      const t = history[i];
      if (!t.artist_id) continue;
      if (t.outcome === 'early_skip') {
        addArtist(t.artist_id, t.artist, -3);
      } else if (t.outcome === 'mid_skip') {
        addArtist(t.artist_id, t.artist, -1);
      } else if (t.outcome === 'completed') {
        const c = (completedCounts.get(t.id) || 0) + 1;
        completedCounts.set(t.id, c);
        addArtist(t.artist_id, t.artist, c > 1 ? 3 : 2);
        if (i < 12) addAlbumId(t.album_id);
      } else if (t.outcome === 'played') {
        addArtist(t.artist_id, t.artist, 1);
        if (i < 12) addAlbumId(t.album_id);
      }
      // Note: 'started' plays no longer inflate artist weight before real engagement is measured!
    }

    const seedArtists = [...artistMap.values()]
      .filter((a) => a.weight > 0 && !dislikedArtistSet.has(a.id))
      .sort((a, b) => b.weight - a.weight);

    const now = Date.now();
    const waveRecentTrackIds = db.getWaveRecentTrackIds
      ? db.getWaveRecentTrackIds(now - 14 * 86400000, 400)
      : [];
    const waveRecentArtistCounts = db.getWaveRecentArtistCounts
      ? db.getWaveRecentArtistCounts(now - 2 * 86400000)
      : {};
    const recent14d = new Set(
      history.filter((h) => now - Number(h.played_at || 0) < 14 * 86400000).map((h) => h.id),
    );
    const forgottenFavorites = favorites
      .filter((t) => !recent14d.has(t.id) && !dislikedTrackIds.includes(t.id))
      .slice(0, 30);

    return {
      seedArtists,
      seedAlbumIds: albumIds.slice(0, 8),
      likedTrackIds: favorites.map((t) => t.id),
      recentTrackIds: history.slice(0, 60).map((t) => t.id),
      dislikedTrackIds,
      dislikedArtistIds,
      waveRecentTrackIds,
      waveRecentArtistCounts,
      forgottenFavorites,
    };
  }

  return async function handleMusicRequest(req, res, u) {
    const pathname = u.pathname;
    if (!pathname.startsWith('/api/catalog/') && !pathname.startsWith('/api/music/')) {
      return false;
    }
    if (
      onLibraryMutate &&
      ['POST', 'PATCH', 'PUT', 'DELETE'].includes(req.method) &&
      /^\/api\/music\/(favorites|playlists|albums|artists|dislikes)(\/|$)/.test(pathname)
    ) {
      res.once?.('finish', () => {
        if (res.statusCode >= 200 && res.statusCode < 300) onLibraryMutate();
      });
    }

    if (pathname === '/api/catalog/search') {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const q = (u.searchParams.get('q') || '').trim();
      const type = u.searchParams.get('type') || 'all';
      if (type === 'tracks' && u.searchParams.has('index')) {
        const index = Number(u.searchParams.get('index'));
        if (!Number.isInteger(index) || index < 0 || index > 100000)
          return (json(res, 400, { error: 'Некорректная позиция поиска' }), true);
        json(res, 200, await catalog.searchTrackPage(q, index));
        return true;
      }
      if (q.length >= 2 && u.searchParams.get('record') !== '0') {
        db.recordSearch(q);
      }
      const result = await catalog.searchCatalog(q, type);
      json(res, 200, result);
      return true;
    }

    if (pathname === '/api/catalog/charts') {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const result = await catalog.getCharts(buildUserProfile());
      json(res, 200, result);
      return true;
    }

    if (pathname === '/api/catalog/home') {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const genreId = Number(u.searchParams.get('genre') || 0);
      const refresh = u.searchParams.get('refresh') === '1';
      const result = await catalog.getHomeFeed(genreId, {
        userProfile: buildUserProfile(),
        refresh,
      });
      json(res, 200, result);
      return true;
    }

    if (pathname === '/api/catalog/mix') {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const rawIds = (u.searchParams.get('artists') || '')
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
      const result = await catalog.getArtistMix(rawIds);
      json(res, 200, result);
      return true;
    }

    if (pathname === '/api/catalog/wave') {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const excludeIds = (u.searchParams.get('exclude') || '')
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
      const mood = u.searchParams.get('mood') || 'any';
      const character = u.searchParams.get('character') || '';
      const language = u.searchParams.get('language') || 'any';
      const sessionLiked = (u.searchParams.get('session_liked') || '')
        .split(',')
        .map(Number)
        .filter((n) => n > 0);
      const sessionSkipped = (u.searchParams.get('session_skipped') || '')
        .split(',')
        .map(Number)
        .filter((n) => n > 0);
      const sourcesRaw = u.searchParams.get('sources') || '';
      const sources = sourcesRaw
        ? sourcesRaw
            .split(',')
            .map((s) => s.trim().toLowerCase())
            .filter(Boolean)
        : null;
      const seedArtistId = Number(u.searchParams.get('seed_artist') || 0);
      const seedPlaylistId = (u.searchParams.get('seed_playlist') || '').trim();
      const userProfile = buildUserProfile();
      if (seedArtistId > 0) {
        userProfile.seedArtists = [
          { id: seedArtistId, name: '', weight: 20 },
          ...(userProfile.seedArtists || []),
        ];
      } else if (seedPlaylistId) {
        const pl = (db.getPlaylists() || []).find((p) => p.id === seedPlaylistId);
        if (pl?.tracks?.length) {
          const map = new Map();
          for (const t of pl.tracks) {
            if (Number(t.artist_id) > 0) {
              const id = Number(t.artist_id);
              const prev = map.get(id) || { id, name: t.artist || '', weight: 0 };
              prev.weight += 8;
              map.set(id, prev);
            }
            for (const c of t.contributors || []) {
              if (Number(c.id) > 0) {
                const id = Number(c.id);
                const prev = map.get(id) || { id, name: c.name || '', weight: 0 };
                prev.weight += 5;
                map.set(id, prev);
              }
            }
          }
          const plSeeds = [...map.values()].sort((a, b) => b.weight - a.weight).slice(0, 12);
          if (plSeeds.length) userProfile.seedArtists = plSeeds;
        }
      }
      const result = await catalog.getPersonalWave(userProfile, {
        excludeIds,
        mood,
        character,
        language,
        sessionLiked,
        sessionSkipped,
        sources,
        db,
      });
      json(res, 200, result);
      return true;
    }

    if (pathname === '/api/catalog/artist-suggestions') {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const index = Number(u.searchParams.get('index') || 0);
      const result = await catalog.getArtistSuggestions(buildUserProfile(), index);
      json(res, 200, result);
      return true;
    }

    const artistRelatedMatch = pathname.match(/^\/api\/catalog\/artist\/([^/]+)\/related$/);
    if (artistRelatedMatch) {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const artistId = decodeSegment(artistRelatedMatch[1]);
      const result = await catalog.getRelatedArtistsList(artistId);
      json(res, 200, result);
      return true;
    }

    const playlistCatalogMatch = pathname.match(/^\/api\/catalog\/playlist\/([^/]+)$/);
    if (playlistCatalogMatch) {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const playlistId = decodeSegment(playlistCatalogMatch[1]);
      const result = await catalog.getCatalogPlaylist(playlistId, buildUserProfile());
      json(res, 200, result);
      return true;
    }

    const artistCatalogMatch = pathname.match(/^\/api\/catalog\/artist\/([^/]+)$/);
    if (artistCatalogMatch) {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const artistId = decodeSegment(artistCatalogMatch[1]);
      const result = await catalog.getArtist(artistId);
      json(res, 200, result);
      return true;
    }

    const albumCatalogMatch = pathname.match(/^\/api\/catalog\/album\/([^/]+)$/);
    if (albumCatalogMatch) {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const albumId = decodeSegment(albumCatalogMatch[1]);
      try {
        const result = await catalog.getAlbum(albumId);
        json(res, 200, result);
      } catch (err) {
        const saved = db.getSavedAlbum?.(Number(albumId));
        if (saved) {
          const tracks = db.getAlbumTracks?.(Number(albumId)) || [];
          json(res, 200, { album: saved, tracks, offline: true });
          return true;
        }
        throw err;
      }
      return true;
    }

    const trackCatalogMatch = pathname.match(/^\/api\/catalog\/track\/([^/]+)$/);
    if (trackCatalogMatch) {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const trackId = decodeSegment(trackCatalogMatch[1]);
      const result = await catalog.getTrack(trackId);
      json(res, 200, result);
      return true;
    }

    if (pathname === '/api/music/prepare') {
      if (req.method !== 'POST')
        return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const body = await bodyJSON(req);
      if (!Array.isArray(body.tracks)) {
        json(res, 400, { error: 'Ожидается массив tracks' });
        return true;
      }
      resolver.prepareTracks(body.tracks);
      json(res, 202, { ok: true });
      return true;
    }

    const streamMatch = pathname.match(/^\/api\/music\/stream\/([^/]+)$/);
    if (streamMatch) {
      if (!['GET', 'HEAD'].includes(req.method)) {
        json(res, 405, { error: 'Метод не поддерживается' });
        return true;
      }
      const id = decodeSegment(streamMatch[1]);
      const track = await resolveTrackRecord(id, null, u.searchParams);
      if (!track) {
        json(res, 404, { error: 'Трек не найден' });
        return true;
      }
      await resolver.streamTrack(req, res, track, {
        refresh: u.searchParams.get('refresh') === '1',
      });
      return true;
    }

    const sourcesMatch = pathname.match(/^\/api\/music\/sources\/([^/]+)$/);
    if (sourcesMatch) {
      const id = decodeSegment(sourcesMatch[1]);
      if (req.method === 'GET') {
        const track = await resolveTrackRecord(id, null, u.searchParams);
        if (!track) {
          json(res, 404, { error: 'Трек не найден' });
          return true;
        }
        const candidates = await resolver.listCandidates(track);
        json(res, 200, { candidates });
        return true;
      }
      if (req.method === 'POST') {
        const body = await bodyJSON(req);
        const track = await resolveTrackRecord(id, body.track, u.searchParams);
        if (!track) {
          json(res, 404, { error: 'Трек не найден' });
          return true;
        }
        await resolver.setOverride(track, body);
        json(res, 200, { ok: true });
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    const downloadMatch = pathname.match(/^\/api\/music\/download\/([^/]+)$/);
    if (downloadMatch) {
      if (req.method !== 'POST')
        return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const id = decodeSegment(downloadMatch[1]);
      const body = await bodyJSON(req, 262144, { optional: true });
      const track = await resolveTrackRecord(id, body.track, u.searchParams);
      if (!track) {
        json(res, 404, { error: 'Трек не найден' });
        return true;
      }
      if (typeof enqueueDownload !== 'function') {
        json(res, 501, { error: 'Загрузка недоступна' });
        return true;
      }

      let pageUrl = '';
      let service = 'youtube';
      if (
        track.source === 'soundcloud' ||
        String(track.source_url || '')
          .toLowerCase()
          .includes('soundcloud.com')
      ) {
        pageUrl = track.source_url;
        service = 'soundcloud';
      } else if (
        track.source === 'youtube' &&
        /^https:\/\/(?:www\.|m\.|music\.)?youtube\.com\/watch\?v=/.test(track.source_url || '')
      ) {
        pageUrl = track.source_url;
        service = 'youtube';
      } else {
        const mapping = (await resolver.resolveTrack(track)) || db.getMapping(track.id);
        pageUrl = mapping?.page_url || track.source_url || '';
        service = mapping?.provider === 'soundcloud' ? 'soundcloud' : 'youtube';
      }

      if (!pageUrl) {
        json(res, 404, { error: 'Не удалось найти источник для скачивания' });
        return true;
      }

      const enqueued = await enqueueDownload({
        url: pageUrl,
        service,
        format: body.format || 'mp3',
        quality: String(body.quality || '320'),
        title: track.title,
        artist: track.artist,
        album: track.album,
        coverUrl: track.cover_url,
        catalogTrackId: track.id,
      });
      const jobId = typeof enqueued === 'string' ? enqueued : enqueued?.id;
      if (jobId) db.setTrackJobId(track.id, jobId);
      json(res, 202, { id: jobId, duplicate: Boolean(enqueued?.duplicate) });
      return true;
    }

    const lyricsMatch = pathname.match(/^\/api\/music\/lyrics\/([^/]+)$/);
    if (lyricsMatch) {
      const id = decodeSegment(lyricsMatch[1]);
      if (req.method === 'GET') {
        const track = await resolveTrackRecord(id, null, u.searchParams);
        if (!track) {
          json(res, 404, { error: 'Трек не найден' });
          return true;
        }
        const result = await lyrics.getLyrics(db, track, {
          force: u.searchParams.get('force') === '1',
        });
        json(res, 200, result);
        return true;
      }
      if (req.method === 'PATCH') {
        const body = await bodyJSON(req);
        const updated = lyrics.updateLyricsOffset(db, id, body.offset_ms);
        onLibraryMutate?.();
        json(res, 200, updated);
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    const geniusMatch = pathname.match(/^\/api\/music\/genius\/([^/]+)$/);
    if (geniusMatch) {
      const id = decodeSegment(geniusMatch[1]);
      if (req.method === 'GET') {
        const track = await resolveTrackRecord(id, null, u.searchParams);
        if (!track) {
          json(res, 404, { error: 'Трек не найден' });
          return true;
        }
        const token =
          process.env.GENIUS_API_TOKEN ||
          u.searchParams.get('token') ||
          settings?.geniusApiToken ||
          '';
        const result = await lyrics.getGenius(db, track, {
          apiToken: token,
          force: u.searchParams.get('force') === '1',
        });
        json(res, 200, result);
        return true;
      }
      if (req.method === 'POST') {
        const body = await bodyJSON(req, 2 * 1024 * 1024);
        const saved = lyrics.saveGeniusFromWebview(db, id, body);
        json(res, 200, saved);
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    if (pathname === '/api/music/library') {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      json(res, 200, {
        favorites: db.getFavorites(),
        savedTracks: db.getSavedTracks(),
        playlists: db.getPlaylists(),
        savedAlbums: db.getSavedAlbums(),
        followedArtists: db.getFollowedArtists(),
        tasteArtists: db.getTasteArtists ? db.getTasteArtists() : [],
        history: db.getHistory(),
        searchHistory: db.getSearchHistory(),
        dislikes: db.getDislikes ? db.getDislikes() : [],
        cachedIds: db.getCachedTrackIds(),
        pinnedCacheIds: db.getPinnedCachedTrackIds ? db.getPinnedCachedTrackIds() : [],
        lyricsOffsets: Object.fromEntries(
          (db.getAllLyricsOffsets ? db.getAllLyricsOffsets() : []).map((row) => [
            row.track_id,
            row.offset_ms,
          ]),
        ),
      });
      return true;
    }

    const savedMatch = pathname.match(/^\/api\/music\/saved\/([^/]+)$/);
    if (savedMatch && ['POST', 'DELETE'].includes(req.method)) {
      const id = decodeSegment(savedMatch[1]);
      const saving = req.method === 'POST';
      const track = saving ? (await bodyJSON(req)).track : { id };
      if (!id || track?.id !== id || (saving && !track.title)) {
        json(res, 400, { error: 'Не удалось определить трек' });
        return true;
      }
      db.setSavedTrack(track, saving);
      json(res, 200, { ok: true });
      return true;
    }

    const favMatch = pathname.match(/^\/api\/music\/favorites\/([^/]+)$/);
    if (favMatch) {
      const id = decodeSegment(favMatch[1]);
      if (req.method === 'POST') {
        const body = await bodyJSON(req, 262144, { optional: true });
        const track = await resolveTrackRecord(id, body.track, u.searchParams);
        if (!track) {
          json(res, 404, { error: 'Трек не найден' });
          return true;
        }
        const updated = db.setFavorite(track.id, true);
        json(res, 200, updated);
        return true;
      }
      if (req.method === 'DELETE') {
        const updated = db.setFavorite(id, false);
        json(res, 200, updated || { ok: true, id, is_favorite: false });
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    if (pathname === '/api/music/playlists') {
      if (req.method === 'GET') {
        json(res, 200, db.getPlaylists());
        return true;
      }
      if (req.method === 'POST') {
        const body = await bodyJSON(req);
        if (!String(body.title || '').trim()) {
          json(res, 400, { error: 'Укажите название плейлиста' });
          return true;
        }
        const created = db.createPlaylist({
          title: body.title,
          description: body.description || '',
          cover_url: body.cover_url || '',
          tracks: Array.isArray(body.tracks) ? body.tracks : [],
          trackIds: Array.isArray(body.trackIds) ? body.trackIds : [],
        });
        json(res, 201, created);
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    const playlistItemMatch = pathname.match(/^\/api\/music\/playlists\/([^/]+)$/);
    if (playlistItemMatch) {
      const playlistId = decodeSegment(playlistItemMatch[1]);
      if (req.method === 'PATCH') {
        const body = await bodyJSON(req);
        const updated = db.updatePlaylist(playlistId, body);
        if (!updated) {
          json(res, 404, { error: 'Плейлист не найден' });
          return true;
        }
        json(res, 200, updated);
        return true;
      }
      if (req.method === 'DELETE') {
        const deleted = db.deletePlaylist(playlistId);
        if (!deleted) {
          json(res, 404, { error: 'Плейлист не найден' });
          return true;
        }
        json(res, 200, { ok: true });
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    const playlistCoverServeMatch = pathname.match(/^\/api\/music\/playlist-cover\/([^/]+)$/);
    if (playlistCoverServeMatch) {
      if (!['GET', 'HEAD'].includes(req.method)) {
        json(res, 405, { error: 'Метод не поддерживается' });
        return true;
      }
      const rawName = decodeSegment(playlistCoverServeMatch[1]);
      if (!/^[a-zA-Z0-9_-]{1,80}\.(jpg|png|webp)$/.test(rawName) || !downloads) {
        json(res, 404, { error: 'Обложка не найдена' });
        return true;
      }
      const coverPath = path.join(downloads, 'playlist-covers', rawName);
      try {
        const buf = await readFile(coverPath);
        const mime = rawName.endsWith('.png')
          ? 'image/png'
          : rawName.endsWith('.webp')
            ? 'image/webp'
            : 'image/jpeg';
        res.writeHead(200, {
          'Content-Type': mime,
          'Content-Length': buf.length,
          'Cache-Control': 'public, max-age=3600',
        });
        res.end(req.method === 'HEAD' ? undefined : buf);
      } catch {
        json(res, 404, { error: 'Обложка не найдена' });
      }
      return true;
    }

    const playlistOrderMatch = pathname.match(/^\/api\/music\/playlists\/([^/]+)\/tracks\/order$/);
    if (playlistOrderMatch) {
      if (req.method !== 'PUT') {
        json(res, 405, { error: 'Метод не поддерживается' });
        return true;
      }
      const playlistId = decodeSegment(playlistOrderMatch[1]);
      const body = await bodyJSON(req);
      if (!Array.isArray(body.trackIds)) {
        json(res, 400, { error: 'Ожидается массив trackIds' });
        return true;
      }
      const updated = db.reorderPlaylistTracks(playlistId, body.trackIds);
      if (!updated) {
        json(res, 404, { error: 'Плейлист не найден' });
        return true;
      }
      json(res, 200, updated);
      return true;
    }

    const playlistDuplicateMatch = pathname.match(/^\/api\/music\/playlists\/([^/]+)\/duplicate$/);
    if (playlistDuplicateMatch) {
      if (req.method !== 'POST') {
        json(res, 405, { error: 'Метод не поддерживается' });
        return true;
      }
      const playlistId = decodeSegment(playlistDuplicateMatch[1]);
      const duplicated = db.duplicatePlaylist(playlistId);
      if (!duplicated) {
        json(res, 404, { error: 'Плейлист не найден' });
        return true;
      }
      json(res, 201, duplicated);
      return true;
    }

    const playlistCoverUploadMatch = pathname.match(/^\/api\/music\/playlists\/([^/]+)\/cover$/);
    if (playlistCoverUploadMatch) {
      const playlistId = decodeSegment(playlistCoverUploadMatch[1]);
      if (!/^[a-zA-Z0-9_-]{1,80}$/.test(playlistId)) {
        json(res, 400, { error: 'Некорректный ID плейлиста' });
        return true;
      }
      if (req.method === 'DELETE') {
        const coversDir = path.join(downloads, 'playlist-covers');
        for (const ext of ['jpg', 'png', 'webp']) {
          await unlink(path.join(coversDir, `${playlistId}.${ext}`)).catch(() => {});
        }
        const updated = db.updatePlaylist(playlistId, { cover_url: '' });
        if (!updated) {
          json(res, 404, { error: 'Плейлист не найден' });
          return true;
        }
        json(res, 200, updated);
        return true;
      }
      if (req.method === 'POST') {
        const body = await bodyJSON(req, 3 * 1024 * 1024);
        const dataUrl = String(body.dataUrl || '');
        const match = dataUrl.match(/^data:image\/(jpeg|png|webp);base64,([A-Za-z0-9+/=]+)$/);
        if (!match) {
          json(res, 400, { error: 'Поддерживаются изображения JPEG, PNG или WebP' });
          return true;
        }
        const ext = match[1] === 'jpeg' ? 'jpg' : match[1];
        const buf = Buffer.from(match[2], 'base64');
        if (!buf.length || buf.length > 2 * 1024 * 1024) {
          json(res, 413, { error: 'Размер обложки не должен превышать 2 МБ' });
          return true;
        }
        const coversDir = path.join(downloads, 'playlist-covers');
        await mkdir(coversDir, { recursive: true });
        for (const other of ['jpg', 'png', 'webp']) {
          if (other !== ext) {
            await unlink(path.join(coversDir, `${playlistId}.${other}`)).catch(() => {});
          }
        }
        const fileName = `${playlistId}.${ext}`;
        await writeFile(path.join(coversDir, fileName), buf);
        const coverUrl = `/api/music/playlist-cover/${fileName}?v=${Date.now()}`;
        const updated = db.updatePlaylist(playlistId, { cover_url: coverUrl });
        if (!updated) {
          json(res, 404, { error: 'Плейлист не найден' });
          return true;
        }
        json(res, 200, updated);
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    const playlistTracksAddMatch = pathname.match(/^\/api\/music\/playlists\/([^/]+)\/tracks$/);
    if (playlistTracksAddMatch) {
      if (req.method === 'PATCH') {
        const { trackId, targetId } = await bodyJSON(req);
        if (typeof trackId !== 'string' || typeof targetId !== 'string')
          return (json(res, 400, { error: 'Укажите трек и новое место в списке.' }), true);
        const updated = db.movePlaylistTrack(
          decodeSegment(playlistTracksAddMatch[1]),
          trackId,
          targetId,
        );
        if (!updated)
          return (
            json(res, 409, { error: 'Состав плейлиста изменился. Повторите перемещение.' }),
            true
          );
        json(res, 200, updated);
        return true;
      }
      if (req.method !== 'POST')
        return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const playlistId = decodeSegment(playlistTracksAddMatch[1]);
      const body = await bodyJSON(req);
      const trackInput = body.track || body.trackId;
      if (!trackInput) {
        json(res, 400, { error: 'Укажите трек для добавления' });
        return true;
      }
      const updated = db.addTrackToPlaylist(playlistId, trackInput);
      if (!updated) {
        json(res, 404, { error: 'Плейлист не найден' });
        return true;
      }
      json(res, 200, updated);
      return true;
    }

    const playlistTrackDelMatch = pathname.match(
      /^\/api\/music\/playlists\/([^/]+)\/tracks\/([^/]+)$/,
    );
    if (playlistTrackDelMatch) {
      if (req.method !== 'DELETE') {
        json(res, 405, { error: 'Метод не поддерживается' });
        return true;
      }
      const playlistId = decodeSegment(playlistTrackDelMatch[1]);
      const trackId = decodeSegment(playlistTrackDelMatch[2]);
      const updated = db.removeTrackFromPlaylist(playlistId, trackId);
      if (!updated) {
        json(res, 404, { error: 'Плейлист не найден' });
        return true;
      }
      json(res, 200, updated);
      return true;
    }

    const albumSaveMatch = pathname.match(/^\/api\/music\/albums\/([^/]+)$/);
    if (albumSaveMatch) {
      const albumId = Number(decodeSegment(albumSaveMatch[1]));
      if (!Number.isFinite(albumId) || albumId <= 0) {
        json(res, 400, { error: 'Некорректный ID альбома' });
        return true;
      }
      if (req.method === 'POST') {
        const body = await bodyJSON(req, 262144, { optional: true });
        let albumData = body.album;
        let albumTracks = Array.isArray(body.tracks) ? body.tracks : [];
        if ((!albumData || !albumTracks.length) && catalog?.getAlbum) {
          try {
            const fetched = await catalog.getAlbum(albumId);
            if (!albumData && fetched?.album) albumData = fetched.album;
            if (!albumTracks.length && Array.isArray(fetched?.tracks)) albumTracks = fetched.tracks;
          } catch {}
        }
        const saved = db.saveAlbum({ ...(albumData || {}), album_id: albumId });
        if (albumTracks.length) {
          const normalizedAlbumTracks = albumTracks
            .filter((t) => t && (t.id || t.deezer_id))
            .map((t, idx) => ({
              ...t,
              album_id: Number(t.album_id || albumId),
              album: t.album || saved.title,
              cover_url: t.cover_url || saved.cover_url,
              disc_number: Math.max(1, Number(t.disc_number ?? t.disk_number ?? 1) || 1),
              track_position: Math.max(1, Number(t.track_position ?? idx + 1) || idx + 1),
            }));
          if (db.setAlbumTracks) {
            db.setAlbumTracks(albumId, normalizedAlbumTracks);
          } else {
            db.upsertTracks(normalizedAlbumTracks);
          }
        }
        json(res, 200, saved);
        return true;
      }
      if (req.method === 'DELETE') {
        db.unsaveAlbum(albumId);
        json(res, 200, { ok: true });
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    const artistFollowMatch = pathname.match(/^\/api\/music\/artists\/([^/]+)$/);
    if (artistFollowMatch) {
      const artistId = Number(decodeSegment(artistFollowMatch[1]));
      if (!Number.isFinite(artistId) || artistId <= 0) {
        json(res, 400, { error: 'Некорректный ID исполнителя' });
        return true;
      }
      if (req.method === 'POST') {
        const body = await bodyJSON(req, 262144, { optional: true });
        let artistData = body.artist;
        if (!artistData && catalog?.getArtist) {
          try {
            artistData = (await catalog.getArtist(artistId))?.artist;
          } catch {}
        }
        const followed = db.followArtist({ ...(artistData || {}), artist_id: artistId });
        json(res, 200, followed);
        return true;
      }
      if (req.method === 'DELETE') {
        db.unfollowArtist(artistId);
        json(res, 200, { ok: true });
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    if (pathname === '/api/music/taste-artists') {
      if (req.method === 'GET') {
        json(res, 200, { artists: db.getTasteArtists ? db.getTasteArtists() : [] });
        return true;
      }
      if (req.method === 'PUT') {
        const body = await bodyJSON(req);
        const list = Array.isArray(body.artists) ? body.artists : [];
        if (list.length > 500) {
          json(res, 400, { error: 'Выберите не больше 500 исполнителей.' });
          return true;
        }
        const saved = db.setTasteArtists ? db.setTasteArtists(list) : [];
        json(res, 200, { artists: saved });
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    if (pathname === '/api/music/history') {
      if (req.method === 'POST') {
        const body = await bodyJSON(req);
        const trackInput = body.track || body.trackId;
        if (!trackInput) {
          json(res, 400, { error: 'Укажите трек' });
          return true;
        }
        const meta = {
          durationPlayedSec: body.durationPlayedSec,
          trackDurationSec: body.trackDurationSec,
          completionRatio: body.completionRatio,
          outcome: body.outcome,
        };
        const recorded =
          body.updateOutcome && db.recordPlayOutcome
            ? db.recordPlayOutcome(trackInput, meta)
            : db.recordPlay(trackInput, meta);
        if (
          (body.context === 'wave' || body.context === 'wave-offline') &&
          db.recordWavePlay &&
          recorded?.id
        ) {
          db.recordWavePlay(
            recorded.id,
            recorded.artist_id || 0,
            body.mood || 'any',
            body.sessionId || '',
            body.outcome || 'started',
          );
        }
        json(res, 200, recorded);
        return true;
      }
      if (req.method === 'DELETE') {
        db.clearHistory();
        json(res, 200, { ok: true });
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    if (pathname === '/api/music/dislikes') {
      if (req.method === 'GET') {
        json(res, 200, db.getDislikes ? db.getDislikes() : []);
        return true;
      }
      if (req.method === 'POST') {
        const body = await bodyJSON(req);
        if (
          body.kind === 'artist' &&
          (body.artist?.id || body.artist?.artist_id || body.artistId)
        ) {
          const item = db.dislikeArtist(
            body.artist || { id: body.artistId, name: body.name || '' },
          );
          json(res, 200, item);
          return true;
        }
        if (body.track?.id) {
          const item = db.dislikeTrack(body.track);
          json(res, 200, item);
          return true;
        }
        json(res, 400, { error: 'Укажите трек или исполнителя' });
        return true;
      }
      json(res, 405, { error: 'Метод не поддерживается' });
      return true;
    }

    const dislikeDelMatch = pathname.match(/^\/api\/music\/dislikes\/([^/]+)$/);
    if (dislikeDelMatch) {
      if (req.method !== 'DELETE') {
        json(res, 405, { error: 'Метод не поддерживается' });
        return true;
      }
      const itemKey = decodeSegment(dislikeDelMatch[1]);
      db.removeDislike(itemKey);
      json(res, 200, { ok: true });
      return true;
    }

    if (pathname === '/api/music/search-history') {
      if (req.method !== 'DELETE')
        return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const q = u.searchParams.get('q');
      if (q !== null) db.removeSearchHistory(q);
      else db.clearSearchHistory();
      json(res, 200, { ok: true });
      return true;
    }

    if (pathname === '/api/music/cache') {
      if (req.method !== 'GET') return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      json(res, 200, resolver.cacheStats());
      return true;
    }

    if (pathname === '/api/music/cache/clear') {
      if (req.method !== 'POST')
        return (json(res, 405, { error: 'Метод не поддерживается' }), true);
      const result = await resolver.clearCache();
      json(res, 200, result);
      return true;
    }

    if (pathname === '/api/music/import-external/parse') {
      if (req.method !== 'POST') {
        json(res, 405, { error: 'Метод не поддерживается' });
        return true;
      }
      const body = await bodyJSON(req);
      const urlStr = String(body.url || '').trim();
      const textStr = String(body.text || '').trim();
      const ua =
        'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';
      try {
        let source = 'text';
        let title = 'Импортированный плейлист';
        let tracks = [];
        if (urlStr) {
          const spUri = urlStr.match(/^spotify:(playlist|album|track):([a-zA-Z0-9]{10,32})$/i);
          if (spUri || /spotify\.com/i.test(urlStr)) {
            source = 'spotify';
            const m = spUri || urlStr.match(/\/(playlist|album|track)\/([a-zA-Z0-9]{10,32})/i);
            if (!m) throw new Error('Неподдерживаемая ссылка Spotify');
            const r = await fetch(`https://open.spotify.com/embed/${m[1].toLowerCase()}/${m[2]}`, {
              headers: { 'User-Agent': ua },
              signal: AbortSignal.timeout(12000),
            });
            if (!r.ok) throw new Error(`Spotify HTTP ${r.status}`);
            const html = await r.text();
            const nm = html.match(
              /<script[^>]*id=["']__NEXT_DATA__["'][^>]*>([\s\S]*?)<\/script>/i,
            );
            const data = nm ? JSON.parse(nm[1]) : null;
            const entity = data?.props?.pageProps?.state?.data?.entity;
            title = String(entity?.name || entity?.title || 'Импорт из Spotify').trim();
            for (const item of entity?.trackList || []) {
              const t = String(item?.title || '').trim();
              const a = String(item?.subtitle || '')
                .replace(/\u00a0/g, ' ')
                .trim();
              if (t) tracks.push({ artist: a, title: t });
            }
          } else if (/music\.yandex\./i.test(urlStr)) {
            source = 'yandex';
            const parsedUrl = new URL(urlStr);
            const um = parsedUrl.pathname.match(/^\/users\/([^/]+)\/playlists\/(\d+)/i);
            const pm = parsedUrl.pathname.match(/^\/playlists\/([a-z0-9._-]+)/i);
            const am = parsedUrl.pathname.match(/^\/album\/(\d+)/i);
            let rawTracks = [];
            if (um) {
              const r = await fetch(
                `https://api.music.yandex.net/users/${encodeURIComponent(um[1])}/playlists/${encodeURIComponent(um[2])}`,
                {
                  headers: { 'User-Agent': 'Yandex-Music-API' },
                  signal: AbortSignal.timeout(12000),
                },
              );
              if (r.ok) {
                const j = await r.json();
                title = String(j?.result?.title || 'Импорт из Яндекс Музыки').trim();
                rawTracks = j?.result?.tracks || [];
              }
            } else if (pm) {
              const r = await fetch(
                `https://api.music.yandex.net/playlist/${encodeURIComponent(pm[1])}`,
                {
                  headers: { 'User-Agent': 'Yandex-Music-API' },
                  signal: AbortSignal.timeout(12000),
                },
              );
              if (r.ok) {
                const j = await r.json();
                const root = j?.result || j;
                title = String(root?.title || 'Импорт из Яндекс Музыки').trim();
                rawTracks = root?.tracks || [];
              }
            } else if (am) {
              const r = await fetch(
                `https://api.music.yandex.net/albums/${encodeURIComponent(am[1])}/with-tracks`,
                {
                  headers: { 'User-Agent': 'Yandex-Music-API' },
                  signal: AbortSignal.timeout(12000),
                },
              );
              if (r.ok) {
                const j = await r.json();
                title = String(j?.result?.title || 'Импорт из Яндекс Музыки').trim();
                rawTracks = (j?.result?.volumes || []).flat();
              }
            } else {
              throw new Error('Неподдерживаемая ссылка Яндекс Музыки');
            }
            for (const item of rawTracks) {
              const tr = item?.track || item;
              const t = String(tr?.title || '').trim();
              if (!t) continue;
              const a = (tr?.artists || [])
                .map((x) => String(x?.name || '').trim())
                .filter(Boolean)
                .join(', ');
              tracks.push({ artist: a, title: t });
            }
          } else {
            throw new Error('Поддерживаются ссылки Яндекс Музыки и Spotify');
          }
        } else if (textStr) {
          const seen = new Set();
          for (const rawLine of textStr.split(/\r?\n/)) {
            let s = rawLine.trim();
            if (!s) continue;
            if (/^#EXTINF:/i.test(s)) {
              const comma = s.indexOf(',');
              if (comma < 0) continue;
              s = s.slice(comma + 1).trim();
            } else if (s.startsWith('#')) {
              continue;
            }
            s = s.replace(/^\d{1,4}[.)]\s+/, '').trim();
            if (!s) continue;
            const sep = [' — ', ' – ', ' - ', '\t'].find((x) => s.includes(x));
            let artist = '';
            let trackTitle = s;
            if (sep) {
              const idx = s.indexOf(sep);
              artist = s.slice(0, idx).trim();
              trackTitle = s.slice(idx + sep.length).trim();
            }
            if (!trackTitle) continue;
            const key = `${artist.toLowerCase()}::${trackTitle.toLowerCase()}`;
            if (seen.has(key)) continue;
            seen.add(key);
            tracks.push({ artist, title: trackTitle });
          }
        }
        if (!tracks.length) throw new Error('Не удалось найти треки для импорта');
        const txt = tracks.map((t) => (t.artist ? `${t.artist} - ${t.title}` : t.title)).join('\n');
        json(res, 200, { source, title, tracks, txt });
      } catch (err) {
        json(res, 400, { error: err?.message || 'Ошибка распознавания импорта' });
      }
      return true;
    }

    if (pathname === '/api/music/cover-proxy') {
      if (!['GET', 'HEAD'].includes(req.method)) {
        json(res, 405, { error: 'Метод не поддерживается' });
        return true;
      }
      const target = u.searchParams.get('url') || '';
      if (!isAllowedCoverUrl(target)) {
        json(res, 400, { error: 'Недопустимый URL обложки' });
        return true;
      }
      const cacheKey = createHash('sha1').update(target).digest('hex');
      const etag = `"${cacheKey}"`;
      if (req.headers['if-none-match'] === etag) {
        res.writeHead(304, {
          'Cache-Control': 'public, max-age=31536000, immutable',
          ETag: etag,
        });
        res.end();
        return true;
      }
      const sendCached = (contentType, buf) => {
        res.writeHead(200, {
          'Content-Type': contentType,
          'Content-Length': buf.length,
          'Cache-Control': 'public, max-age=31536000, immutable',
          ETag: etag,
        });
        res.end(req.method === 'HEAD' ? undefined : buf);
      };
      const memHit = coverMemCache.get(cacheKey);
      if (memHit) {
        sendCached(memHit.contentType, memHit.buf);
        return true;
      }
      const coverCacheDir = downloads ? path.join(downloads, 'cover-cache') : '';
      const binPath = coverCacheDir ? path.join(coverCacheDir, `${cacheKey}.bin`) : '';
      const ctPath = coverCacheDir ? path.join(coverCacheDir, `${cacheKey}.ct`) : '';
      if (binPath) {
        try {
          const info = await stat(binPath);
          if (info.size > 0 && info.size <= 8 * 1024 * 1024) {
            const [buf, ctRaw] = await Promise.all([
              readFile(binPath),
              readFile(ctPath, 'utf8').catch(() => 'image/jpeg'),
            ]);
            const ct = ctRaw.trim().startsWith('image/') ? ctRaw.trim() : 'image/jpeg';
            putCoverMem(cacheKey, { contentType: ct, buf });
            sendCached(ct, buf);
            return true;
          }
        } catch {}
      }
      const upstream = await fetch(target, {
        signal: AbortSignal.timeout(8000),
      });
      if (!isAllowedCoverUrl(upstream.url || target)) {
        await upstream.body?.cancel().catch(() => {});
        json(res, 403, { error: 'Недопустимый редирект обложки' });
        return true;
      }
      if (!upstream.ok) {
        await upstream.body?.cancel().catch(() => {});
        json(res, upstream.status === 404 ? 404 : 502, { error: 'Не удалось загрузить обложку' });
        return true;
      }
      const contentType = upstream.headers.get('content-type') || 'image/jpeg';
      if (!contentType.toLowerCase().startsWith('image/')) {
        await upstream.body?.cancel().catch(() => {});
        json(res, 415, { error: 'Ответ не является изображением' });
        return true;
      }
      if (req.method === 'HEAD' || !upstream.body) {
        const headers = {
          'Content-Type': contentType,
          'Cache-Control': 'public, max-age=31536000, immutable',
          ETag: etag,
        };
        const contentLength = upstream.headers.get('content-length');
        if (contentLength) headers['Content-Length'] = contentLength;
        res.writeHead(200, headers);
        res.end();
        return true;
      }
      const arr = await upstream.arrayBuffer();
      const buf = Buffer.from(arr);
      if (buf.length > 0 && buf.length <= 8 * 1024 * 1024) {
        putCoverMem(cacheKey, { contentType, buf });
        if (coverCacheDir) {
          void mkdir(coverCacheDir, { recursive: true })
            .then(() => Promise.all([writeFile(ctPath, contentType), writeFile(binPath, buf)]))
            .catch(() => {});
        }
      }
      sendCached(contentType, buf);
      return true;
    }

    return false;
  };
}
